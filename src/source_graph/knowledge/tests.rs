use super::*;
use crate::{
    blast_radius::{self, HttpObservation, RuntimeScope, ScopeDecision, TestDisposition},
    browser::cdp::CdpEvent,
};
use std::{
    fs,
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};

static SEQUENCE: AtomicU32 = AtomicU32::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "bdqa-graph-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("src")).unwrap();
        Self(path)
    }

    fn write(&self, path: &str, text: &str) {
        fs::write(self.0.join(path), text).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn commit(&self, message: &str) -> GitOid {
        self.git(&["add", "--", "src"]);
        self.git(&[
            "-c",
            "user.name=Synthetic QA",
            "-c",
            "user.email=qa@example.invalid",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "-m",
            message,
        ]);
        func_diff::resolve_commit_oid_local(&self.0, "HEAD").unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rule(id: &str, source: &str, fingerprint: char) -> RuleBinding {
    RuleBinding {
        id: id.into(),
        story: format!("story-{id}"),
        ba_version: "BA@1".into(),
        hash: fingerprint.to_string().repeat(64),
        approved: true,
        locator: source.into(),
        cases: vec![format!("case-{id}")],
        jira: Some(format!("SYN-{id}")),
    }
}

fn binding(rule: &RuleBinding) -> TestBinding {
    TestBinding {
        id: rule.cases[0].clone(),
        version: "a".repeat(64),
        rule_id: rule.id.clone(),
        rule_hash: rule.hash.clone(),
        fixture_hash: "f".repeat(64),
    }
}

fn coverage(commit: &str, test: &TestBinding, artifact: char) -> CoverageBinding {
    CoverageBinding {
        case_id: test.id.clone(),
        commit: commit.into(),
        test_version: test.version.clone(),
        rule_hash: test.rule_hash.clone(),
        fixture_hash: test.fixture_hash.clone(),
        artifact_hash: artifact.to_string().repeat(64),
        outcome: crate::types::OutcomeStatus::Passed,
    }
}

#[test]
fn sync_adds_tables_to_v2_and_invalidates_only_changed_rule_coverage() -> Result<(), String> {
    let fixture = Fixture::new();
    fixture.write(
        "src/lib.rs",
        "pub fn alpha() -> i64 { 10 }\npub fn beta() -> i64 { 20 }\n",
    );
    fixture.git(&["init", "-q"]);
    let commit = fixture.commit("Synthetic requirements baseline");
    let db = fixture.0.join("source.sqlite");
    crate::source_graph::index(&fixture.0, &db, commit.as_str())?;
    assert_eq!(
        crate::source_graph::query_fts(&db, "alpha", 10)?.hits.len(),
        1
    );
    let scope = digest(fixture.0.to_string_lossy().as_bytes());
    let source = scan::committed(&fixture.0, &scope, &commit)?;
    let alpha = rule("1", "src/lib.rs#alpha", '1');
    let beta = rule("2", "src/lib.rs#beta", '2');
    let first_test = binding(&alpha);
    let second_test = binding(&beta);
    let first_record = coverage(commit.as_str(), &first_test, 'c');
    let second_record = coverage(commit.as_str(), &second_test, 'd');
    let first = sync(
        &db,
        source.clone(),
        [alpha.clone(), beta.clone()],
        [first_test.clone(), second_test.clone()],
        [first_record.clone(), second_record.clone()],
        || Ok(()),
    )?;
    let repeated = sync(
        &db,
        source.clone(),
        [alpha.clone(), beta.clone()],
        [first_test.clone(), second_test.clone()],
        [first_record.clone(), second_record.clone()],
        || Ok(()),
    )?;
    assert_eq!(first.revision, repeated.revision);
    assert_eq!(
        crate::source_graph::query_fts(&db, "alpha", 10)?.hits.len(),
        1
    );
    assert_eq!(
        crate::source_graph::impact_from_paths(&db, &["src/lib.rs".into()], 1)?.revision,
        commit.as_str()
    );
    assert!(
        first
            .nodes
            .values()
            .any(|node| node.kind == NodeKind::JiraTicket)
    );

    let mut changed = alpha.clone();
    changed.hash = "3".repeat(64);
    changed.ba_version = "BA@2".into();
    let mut same = beta.clone();
    same.ba_version = "BA@2".into();
    let second = sync(
        &db,
        source.clone(),
        [changed.clone(), same.clone()],
        [first_test.clone(), second_test.clone()],
        [first_record.clone(), second_record.clone()],
        || Ok(()),
    )?;
    assert_eq!(second.stale_rules, BTreeSet::from([changed.id.clone()]));
    assert_eq!(second.stale_tests, BTreeSet::from([first_test.id.clone()]));
    assert_eq!(
        second.stale_evidence,
        BTreeSet::from([first_record.artifact_hash.clone()])
    );
    assert!(
        second.edges.iter().any(|edge| edge.to
            == format!("evidence:{}", second_record.artifact_hash)
            && !edge.stale)
    );

    changed.approved = false;
    assert!(
        sync(
            &db,
            source.clone(),
            [changed.clone(), same.clone()],
            [],
            [],
            || Err("approval changed".into())
        )
        .is_err()
    );
    assert_eq!(
        store::read(&db, &scope, commit.as_str())?.unwrap().revision,
        second.revision
    );
    let blocked = sync(
        &db,
        source,
        [changed, same],
        [first_test, second_test],
        [first_record, second_record],
        || Ok(()),
    )?;
    assert!(
        blocked.edges.iter().any(|edge| edge.to == "rule:1"
            && edge.provenance == Provenance::Unknown
            && edge.stale)
    );
    let conn = rusqlite::Connection::open(&db).map_err(|err| err.to_string())?;
    let history: i64 = conn
        .query_row("SELECT COUNT(*) FROM graph_ext_snapshots", [], |row| {
            row.get(0)
        })
        .map_err(|err| err.to_string())?;
    assert_eq!(history, 3);
    let edge_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM graph_ext_edges WHERE revision=?1",
            [&first.revision],
            |row| row.get(0),
        )
        .map_err(|err| err.to_string())?;
    assert_eq!(edge_count, first.edges.len() as i64);
    Ok(())
}

#[test]
fn pinned_git_revisions_cover_all_impact_levels_and_bound_runtime_evidence() -> Result<(), String> {
    let fixture = Fixture::new();
    fixture.git(&["init", "-q"]);
    fixture.write(
        "src/shared.ts",
        "export function price() { return 10; }\nexport function legacyPrice() { return 8; }",
    );
    fixture.write(
        "src/service.ts",
        r#"
        import { price, legacyPrice } from './shared';
        export function checkout() {
          price();
          legacyPrice();
          db.query("SELECT value FROM ledger");
        }
        router.post('/members/private', permitSession, checkout);
    "#,
    );
    let base = fixture.commit("Baseline with prior dependency");
    fixture.write("src/shared.ts", "export function price() { return 12; }");
    fixture.write(
        "src/service.ts",
        r#"
        import { price } from './shared';
        export function checkout() {
          price();
          db.query("SELECT value FROM ledger");
        }
        router.post('/members/private', permitSession, checkout);
    "#,
    );
    let head = fixture.commit("New pricing and removed legacy dependency");
    fixture.write("src/dirty.ts", "export function dirtyUncommitted() {}");
    let diff = func_diff::compare_repo_functions(&fixture.0, base.as_str(), head.as_str())?;
    let scope = RuntimeScope::for_repository(
        &fixture.0,
        head.as_str(),
        &"a".repeat(64),
        "synthetic",
        "run-42",
    )?;
    let event = CdpEvent {
        method: "Network.requestWillBeSent".into(),
        params: serde_json::json!({
            "request": {"url":"http://127.0.0.1:4173/members/private?ignored=value", "method":"POST", "headers":{"X-Request-ID":"req-42"}}
        }),
    };
    let http = HttpObservation::from_cdp(scope.clone(), &event, 4173, "src/service.ts")?;
    let logs = r#"{"level":"INFO","method":"POST","path":"/members/private","request_id":"req-42","status":200}"#;
    let trace = blast_radius::correlate(&scope, &http, &scope, logs)?;
    let mut different_build = scope.clone();
    different_build.build = "b".repeat(64);
    assert!(blast_radius::correlate(&scope, &http, &different_build, logs).is_err());
    assert!(blast_radius::correlate(&scope, &http, &scope, &format!("{logs}\n{logs}")).is_err());

    let db = fixture.0.join("impact.sqlite");
    let approved = rule("1", "src/shared.ts#price", '1');
    let test = binding(&approved);
    let before = sync(
        &db,
        scan::committed(&fixture.0, &scope.repository, &base)?,
        [approved.clone()],
        [test.clone()],
        [],
        || Ok(()),
    )?;
    let after = sync(
        &db,
        scan::committed(&fixture.0, &scope.repository, &head)?,
        [approved],
        [test],
        [],
        || Ok(()),
    )?;
    let report = blast_radius::plan(
        &diff,
        &before,
        &after,
        std::slice::from_ref(&scope),
        std::slice::from_ref(&trace),
    );
    assert!(
        report
            .l1_code
            .iter()
            .any(|item| item.label == "legacyPrice" && item.commit == base.as_str())
    );
    assert!(
        report
            .l2_dependencies
            .iter()
            .any(|item| item.label == "checkout"
                && item.via.as_deref() == Some("legacyPrice")
                && item.commit == base.as_str())
    );
    assert!(
        report
            .l3_system
            .iter()
            .any(|item| item.label == "permitSession" && item.provenance == Provenance::Inferred)
    );
    assert!(
        report
            .l3_system
            .iter()
            .any(|item| item.label == "SELECT ledger")
    );
    assert!(report.l3_system.iter().any(
        |item| item.label == "POST /members/private" && item.provenance == Provenance::Observed
    ));
    assert!(
        report
            .l4_business
            .iter()
            .any(|item| item.via.as_deref() == Some("story-1"))
    );
    assert!(
        report
            .l5_tests
            .iter()
            .any(|item| item.case_id == "case-1" && item.disposition == TestDisposition::Selected)
    );
    assert!(
        !after
            .nodes
            .values()
            .any(|node| node.label == "dirtyUncommitted")
    );
    assert_eq!(report.decision, ScopeDecision::Focused);

    let without = blast_radius::plan(&diff, &before, &after, &[], &[]);
    assert_eq!(without.decision, ScopeDecision::BroadenRegression);
    assert!(without.unable_to_verify);
    let stale = blast_radius::plan(&diff, &before, &after, &[different_build], &[trace]);
    assert!(stale.unable_to_verify);
    assert!(
        stale
            .l3_system
            .iter()
            .all(|item| item.provenance != Provenance::Observed)
    );
    let unconfigured_base = scan::committed(&fixture.0, &scope.repository, &base)?;
    let unconfigured = scan::committed(&fixture.0, &scope.repository, &head)?;
    let no_tests = blast_radius::plan(&diff, &unconfigured_base, &unconfigured, &[], &[]);
    assert_eq!(no_tests.decision, ScopeDecision::UnableToVerify);
    assert!(
        no_tests
            .l5_tests
            .iter()
            .any(|test| test.disposition == TestDisposition::Missing)
    );
    Ok(())
}

#[test]
#[ignore = "requires Chrome and an interactive desktop session"]
fn live_cdp_request_correlates_with_actual_loopback_backend_log() -> Result<(), String> {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };
    let fixture = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|err| err.to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|err| err.to_string())?;
    let port = listener.local_addr().map_err(|err| err.to_string())?.port();
    let deadline = Instant::now() + Duration::from_secs(15);
    let server = std::thread::spawn(move || -> Result<String, String> {
        while Instant::now() < deadline {
            let (mut stream, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(30));
                    continue;
                }
                Err(err) => return Err(err.to_string()),
            };
            // Keep the accept loop nonblocking and use timed reads for each connection.
            stream
                .set_nonblocking(false)
                .map_err(|err| err.to_string())?;
            stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .map_err(|err| err.to_string())?;
            let mut reader = BufReader::new(&stream);
            let mut request = String::new();
            reader
                .read_line(&mut request)
                .map_err(|err| err.to_string())?;
            let mut correlation = None;
            for _ in 0..32 {
                let mut header = String::new();
                reader
                    .read_line(&mut header)
                    .map_err(|err| err.to_string())?;
                if header.trim().is_empty() {
                    break;
                }
                if let Some((field, value)) = header.split_once(':')
                    && field.eq_ignore_ascii_case("x-request-id")
                {
                    correlation = Some(value.trim().to_owned());
                }
            }
            let is_test_request = request.starts_with("POST /members/private ");
            let body = if is_test_request {
                "{}"
            } else {
                "<!doctype html><title>Correlation fixture</title>"
            };
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                if is_test_request { "application/json" } else { "text/html" }, body.len(), body).map_err(|err| err.to_string())?;
            if is_test_request {
                return Ok(serde_json::json!({
                    "level": "INFO", "method": "POST", "path": "/members/private", "request_id": correlation, "status": 200
                }).to_string());
            }
        }
        Err("The fixture did not receive the expected request.".into())
    });
    let mut browser =
        crate::browser::OwnedBrowser::launch(&fixture.0.join("profile"), Duration::from_secs(8))?;
    let scope = RuntimeScope {
        repository: "a".repeat(64),
        commit: "b".repeat(40),
        build: "c".repeat(64),
        environment: "synthetic".into(),
        run_id: "live-correlation".into(),
    };
    let request = {
        let cdp = browser.cdp_mut().map_err(|error| format!("{error:?}"))?;
        cdp.send_command("Network.enable", serde_json::json!({}), deadline)?;
        cdp.send_command("Page.enable", serde_json::json!({}), deadline)?;
        cdp.send_command(
            "Page.navigate",
            serde_json::json!({"url":format!("http://127.0.0.1:{port}/")}),
            deadline,
        )?;
        cdp.wait_for_event("Page.loadEventFired", deadline)?;
        cdp.send_command("Runtime.evaluate", serde_json::json!({
            "expression": "fetch('/members/private', {method:'POST',headers:{'X-Request-ID':'live-request'}})"
        }), deadline)?;
        loop {
            let event = cdp.wait_for_event("Network.requestWillBeSent", deadline)?;
            if event
                .params
                .pointer("/request/method")
                .and_then(serde_json::Value::as_str)
                == Some("POST")
            {
                break HttpObservation::from_cdp(scope.clone(), &event, port, "src/service.ts")?;
            }
        }
    };
    let observed_log = server
        .join()
        .map_err(|_| "Loopback fixture thread failed.")??;
    assert!(blast_radius::correlate(&scope, &request, &scope, &observed_log).is_ok());
    let mut stale = scope.clone();
    stale.run_id = "previous-run".into();
    assert!(blast_radius::correlate(&scope, &request, &stale, &observed_log).is_err());
    assert!(browser.close().is_complete());
    Ok(())
}
