use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use ui_automation::mcp_tools::{McpGroup, McpScope, call_tool};
use ui_automation::{runtime, workspace};

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("closure-business-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        runtime::set_host_data_root(&dir.join("data")).unwrap();
        dir
    })
}

fn run_case(
    name: &str,
    goal: &str,
    mut probe: Value,
    status: &'static str,
    response: &'static str,
    database: Option<(&str, &'static str, Value)>,
) -> Value {
    let dir = root().join(name);
    fs::create_dir_all(&dir).unwrap();
    let database_path = dir.join("state.sqlite");
    let (mutation, db_profile) = if let Some((setup, mutation, checks)) = database {
        Connection::open(&database_path)
            .unwrap()
            .execute_batch(setup)
            .unwrap();
        (
            Some(mutation),
            json!({"kind":"sqlite","target":"state.sqlite","read_only_checks":checks}),
        )
    } else {
        (None, Value::Null)
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for (request, status, body) in [
            ("GET /health ", "200 OK", "{}"),
            ("POST /access ", status, response),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with(request), "{line}");
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            if request.starts_with("POST")
                && let Some(sql) = mutation
            {
                Connection::open(&database_path)
                    .unwrap()
                    .execute_batch(sql)
                    .unwrap();
            }
            write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });

    let workspace = workspace::register(&dir).unwrap();
    let id = serde_json::to_value(workspace).unwrap()["id"].clone();
    probe["name"] = json!("submit_access");
    probe["method"] = json!("POST");
    probe["path"] = json!("/access");
    let profile = json!({
        "schema_version":1, "workspace_id":id, "app_type":"api", "base_url":base_url,
        "ready_url":format!("{base_url}/health"), "database":db_profile,
        "logs":{"capture_stdio":true,"files":[]}, "api_checks":[probe]
    });
    fs::write(dir.join(".qa-forge.json"), profile.to_string()).unwrap();
    let result = call_tool(
        McpGroup::Full,
        McpScope::Qa,
        "project_run_universal_qa",
        &json!({"workspace_id":id, "goal":goal, "confirmed":true}),
    )
    .unwrap();
    assert!(
        result["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|step| step["step_id"] == "submit_access"
                && step["assertion"]["observed_status"].is_number()),
        "{result}"
    );
    server.join().unwrap();
    result
}

#[test]
fn successful_submission_requires_a_typed_outcome() {
    let status_only = run_case(
        "created-status-only",
        "Submit access successfully",
        json!({"expected_status":201}),
        "201 Created",
        "{}",
        None,
    );
    assert_eq!(
        status_only["aggregate_status"], "inconclusive",
        "{status_only}"
    );
    for (name, expected, response, verdict) in [
        (
            "false-key",
            "accepted",
            r#"{"accepted":false,"error":"sponsor approval required"}"#,
            "failed",
        ),
        ("string-key", "accepted", r#"{"accepted":"true"}"#, "failed"),
        (
            "nested-key",
            "accepted",
            r#"{"payload":{"accepted":true}}"#,
            "failed",
        ),
        (
            "typed-positive",
            r#""accepted":true"#,
            r#"{"accepted": true}"#,
            "passed",
        ),
    ] {
        let result = run_case(
            name,
            "Submit access successfully",
            json!({"expected_status":200,"expected_contains":expected}),
            "200 OK",
            response,
            None,
        );
        assert_eq!(result["aggregate_status"], verdict, "{result}");
    }
}

#[test]
fn identity_role_and_receipt_must_match_the_committed_record() {
    const SETUP: &str = "CREATE TABLE grants(id INTEGER, person TEXT, role TEXT);
        CREATE TABLE quotas(role TEXT, remaining INTEGER);
        INSERT INTO quotas VALUES ('auditor', 10);";
    for (name, mutation, correlated, verdict) in [
        (
            "count-only",
            "BEGIN; INSERT INTO grants VALUES(7,'Mira','viewer'); UPDATE quotas SET remaining=8; COMMIT;",
            false,
            "inconclusive",
        ),
        (
            "wrong-person",
            "BEGIN; INSERT INTO grants VALUES(7,'Mira','auditor'); UPDATE quotas SET remaining=8; COMMIT;",
            true,
            "inconclusive",
        ),
        (
            "wrong-role",
            "BEGIN; INSERT INTO grants VALUES(7,'Ari','viewer'); UPDATE quotas SET remaining=8; COMMIT;",
            true,
            "inconclusive",
        ),
        (
            "wrong-receipt",
            "BEGIN; INSERT INTO grants VALUES(8,'Ari','auditor'); UPDATE quotas SET remaining=8; COMMIT;",
            true,
            "inconclusive",
        ),
        (
            "matched",
            "BEGIN; INSERT INTO grants VALUES(7,'Ari','auditor'); UPDATE quotas SET remaining=8; COMMIT;",
            true,
            "passed",
        ),
    ] {
        let identity_check = if correlated {
            json!({"name":"access_commit","query":"SELECT id AS transaction_id, person AS identity, role FROM grants","expected_non_empty":true})
        } else {
            json!({"name":"access_count","query":"SELECT count(*) FROM grants","expected_exact":"1"})
        };
        let result = run_case(
            name,
            "Submit access for Ari as auditor and verify quota in sqlite",
            json!({"expected_status":201,"expected_contains":r#""accepted":true"#}),
            "201 Created",
            r#"{"accepted":true,"grant_id":7}"#,
            Some((
                SETUP,
                mutation,
                json!([identity_check, {
                    "name":"quota_remaining","query":"SELECT remaining, role FROM quotas","expected_exact":"8"
                }]),
            )),
        );
        assert_eq!(result["aggregate_status"], verdict, "{result}");
    }
}

#[test]
fn rejection_requires_the_requested_reason_and_unchanged_state() {
    for (name, expected, response, setup, mutation, verdict) in [
        (
            "status-only",
            None,
            r#"{"accepted":false,"error":"role_quota_exceeded"}"#,
            "",
            "",
            "failed",
        ),
        (
            "wrong-oracle",
            Some("role_quota_exceeded"),
            r#"{"accepted":false,"error":"role_quota_exceeded"}"#,
            "",
            "",
            "failed",
        ),
        (
            "state-changed",
            Some("sponsorApproval required"),
            r#"{"accepted":false,"error":"sponsorApproval required"}"#,
            "INSERT INTO grants VALUES (7);",
            "DELETE FROM grants;",
            "inconclusive",
        ),
        (
            "right-reason",
            Some("sponsorApproval required"),
            r#"{"accepted":false,"error":"sponsorApproval required"}"#,
            "",
            "",
            "passed",
        ),
    ] {
        let setup = format!("CREATE TABLE grants(id INTEGER); {setup}");
        let result = run_case(
            name,
            "Verify access rejection for missing sponsor approval and unchanged grants in sqlite",
            json!({"expected_status":422,"expected_contains":expected}),
            "422 Unprocessable Entity",
            response,
            Some((
                &setup,
                mutation,
                json!([{"name":"unchanged_grants","query":"SELECT count(*) FROM grants","expected_exact":"0"}]),
            )),
        );
        assert_eq!(result["aggregate_status"], verdict, "{result}");
    }
}
