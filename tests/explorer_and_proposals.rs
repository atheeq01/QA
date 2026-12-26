use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static PORT_4173_LOCK: Mutex<()> = Mutex::new(());

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_ui_automation")
}

fn temp_file_path(prefix: &str, ext: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "qa_forge_s4b_{prefix}_{}_{nanos}.{ext}",
        std::process::id()
    ))
}

fn run_cli_with_clean_ai_env(args: &[&str], deadline: Duration) -> Output {
    let mut cmd = Command::new(bin_path());
    cmd.args(args)
        .env_remove("GEMINI_API_KEY")
        .env_remove("QA_AI_MODE")
        .env_remove("QA_AI_PROVIDER")
        .env_remove("QA_AI_ALLOW_CLOUD")
        .env_remove("QA_GEMINI_API_BASE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn ui_automation");

    let mut stdout_pipe = child.stdout.take().expect("stdout");
    let mut stderr_pipe = child.stderr.take().expect("stderr");

    let (tx, rx) = mpsc::channel();
    let out_tx = tx.clone();
    let out_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        let _ = out_tx.send(());
        buf
    });
    let err_tx = tx;
    let err_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        let _ = err_tx.send(());
        buf
    });

    for _ in 0..2 {
        if rx.recv_timeout(deadline).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("cli {args:?} timed out after {deadline:?}");
        }
    }

    let status = child.wait().expect("wait");
    let stdout = out_thread.join().expect("join stdout");
    let stderr = err_thread.join().expect("join stderr");
    Output {
        status,
        stdout,
        stderr,
    }
}

fn parse_stdout_json(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&stdout).unwrap_or_else(|err| {
        panic!(
            "expected JSON on stdout, err={err}\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn check_mock_request(stream: &mut TcpStream) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set mock request timeout");
    let mut reader = BufReader::new(stream);
    let mut headers = String::new();
    let mut length = None;
    {
        let mut bounded = (&mut reader).take(8 * 1024);
        loop {
            let mut line = String::new();
            assert!(
                bounded.read_line(&mut line).expect("read request header") > 0,
                "request ended before the header terminator"
            );
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = Some(value.trim().parse::<usize>().expect("valid Content-Length"));
            }
            headers.push_str(&line);
        }
    }
    let length = length.expect("mock POST includes Content-Length");
    assert!(length <= 256 * 1024, "mock POST exceeds the fixture limit");
    let mut body = vec![0; length];
    reader
        .read_exact(&mut body)
        .expect("read complete POST body");
    assert!(headers.contains("x-goog-api-key: SYNTHETIC_EXPLORE_KEY_777"));
    assert!(!String::from_utf8_lossy(&body).contains("SYNTHETIC_TEST_SECRET_VALUE"));
}

struct DevStopGuard {
    run_id: Option<String>,
}

impl Drop for DevStopGuard {
    fn drop(&mut self) {
        if let Some(ref id) = self.run_id {
            let _ = run_cli_with_clean_ai_env(
                &["dev", "stop", "--run-id", id],
                Duration::from_secs(15),
            );
        }
    }
}

#[test]
fn explore_cli_rejects_unapproved_profiles_and_invalid_bounds() {
    let out1 = run_cli_with_clean_ai_env(
        &["explore", "--profile", "unrestricted-crawl"],
        Duration::from_secs(5),
    );
    assert!(!out1.status.success());

    let out2 = run_cli_with_clean_ai_env(&["explore", "--max-states", "0"], Duration::from_secs(5));
    assert!(!out2.status.success());
}

#[test]
fn s4b_bounded_explorer_ai_proposals_and_broken_fixture_replay_verdicts() {
    let _lock = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let start_out = run_cli_with_clean_ai_env(
        &[
            "dev",
            "start",
            "--profile",
            "web-dev",
            "--timeout-ms",
            "25000",
        ],
        Duration::from_secs(30),
    );
    assert!(
        start_out.status.success(),
        "dev start failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&start_out.stdout),
        String::from_utf8_lossy(&start_out.stderr)
    );
    let dev_state = parse_stdout_json(&start_out);
    let run_id = dev_state["run_id"].as_str().expect("run_id").to_string();
    let mut dev_guard = DevStopGuard {
        run_id: Some(run_id.clone()),
    };

    // 1. Offline bounded exploration (`--ai disabled`): visits all 4 screens, skips unsafe/external/disabled/ambiguous/redacted controls.
    let md_path = temp_file_path("explore_summary", "md");
    let ex_out = run_cli_with_clean_ai_env(
        &[
            "explore",
            "--profile",
            "web-nav",
            "--ai",
            "disabled",
            "--report-md",
            md_path.to_str().unwrap(),
        ],
        Duration::from_secs(40),
    );
    assert!(
        ex_out.status.success(),
        "explore failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&ex_out.stdout),
        String::from_utf8_lossy(&ex_out.stderr)
    );
    let ex_rep = parse_stdout_json(&ex_out);
    assert_eq!(ex_rep["schema_version"], 1);
    assert_eq!(ex_rep["stop_reason"], "completed_approved_graph");
    assert_eq!(ex_rep["cleanup_confirmed"], true);
    assert_eq!(ex_rep["ai_advisor"]["status"], "disabled");
    assert_eq!(ex_rep["ai_advisor"]["calls_made"], 0);
    assert_eq!(
        ex_rep["unvisited_approved_edges"].as_array().unwrap().len(),
        0
    );

    let screens: BTreeSet<&str> = ex_rep["visited_states"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["screen"].as_str().unwrap())
        .collect();
    assert_eq!(
        screens,
        BTreeSet::from(["login", "dashboard", "customers", "settings"])
    );
    assert_eq!(ex_rep["traversed_edges"].as_array().unwrap().len(), 6);

    let skipped = ex_rep["skipped_controls"].as_array().unwrap();
    let find_skip = |ctrl: &str| {
        skipped
            .iter()
            .find(|s| s["control_ref"] == ctrl)
            .unwrap_or_else(|| panic!("expected skipped control '{ctrl}' in {skipped:?}"))
    };
    assert_eq!(
        find_skip("delete-all-records")["reason"],
        "not_in_navigation_allowlist"
    );
    assert_eq!(find_skip("external-docs-link")["reason"], "external_link");
    assert_eq!(find_skip("disabled-action")["reason"], "disabled");
    assert_eq!(
        find_skip("[REDACTED_CONTROL]")["reason"],
        "redacted_sensitive"
    );
    assert_eq!(find_skip("open-first")["reason"], "ambiguous_name");
    assert_eq!(find_skip("open-second")["reason"], "ambiguous_name");

    let md_content = fs::read_to_string(&md_path).expect("read explore md");
    assert!(md_content.contains("Bounded Exploration: `web-nav`"));
    let _ = fs::remove_file(&md_path);

    // 2. Tight action budget (`--max-actions 2`) stops cleanly at bound.
    let budget_out = run_cli_with_clean_ai_env(
        &[
            "explore",
            "--profile",
            "web-nav",
            "--max-actions",
            "2",
            "--ai",
            "disabled",
        ],
        Duration::from_secs(35),
    );
    assert!(budget_out.status.success());
    let budget_rep = parse_stdout_json(&budget_out);
    assert_eq!(budget_rep["stop_reason"], "max_actions_reached");
    assert_eq!(budget_rep["actions_performed"], 2);
    assert!(
        !budget_rep["unvisited_approved_edges"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(budget_rep["cleanup_confirmed"], true);

    // 3. Optional Gemini scenario proposal via loopback mock:
    //    - Call 1: valid unapproved scenario proposal -> Advised, `approved: false`, `approval_required: true`.
    //    - Call 2: model attempts `approved: true` (auto-approval) -> rejected (`invalid_model_output`).
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock gemini");
    let mock_port = listener.local_addr().unwrap().port();
    let mock_server = thread::spawn(move || {
        // Response 1: valid proposal
        {
            let (mut s1, _) = listener.accept().expect("accept 1");
            check_mock_request(&mut s1);

            let proposal_text = json!({
                "proposals": [{
                    "id": "PROP-NAV-001",
                    "title": "Dashboard to Customers directory check",
                    "target_screen": "customers",
                    "step_test_ids": ["open-dashboard", "customers-nav", "customers-page"],
                    "rationale": "Verifies primary customer directory navigation edge",
                    "confidence": 0.88,
                    "approved": false,
                    "approval_required": true
                }]
            })
            .to_string();
            let body = json!({
                "candidates": [{
                    "finishReason": "STOP",
                    "content": { "parts": [{ "text": proposal_text }] }
                }],
                "usageMetadata": { "promptTokenCount": 240, "candidatesTokenCount": 65 }
            })
            .to_string();
            let http = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            s1.write_all(http.as_bytes())
                .expect("write valid mock response");
        }
        // Response 2: forbidden auto-approval attempt (`approved: true`)
        {
            let (mut s2, _) = listener.accept().expect("accept 2");
            check_mock_request(&mut s2);
            let bad_text = json!({
                "proposals": [{
                    "id": "PROP-AUTO-APPROVE",
                    "title": "Illegal auto approved scenario",
                    "target_screen": "dashboard",
                    "step_test_ids": ["open-dashboard"],
                    "rationale": "Tries to bypass human review",
                    "confidence": 0.99,
                    "approved": true,
                    "approval_required": false
                }]
            })
            .to_string();
            let body = json!({
                "candidates": [{
                    "finishReason": "STOP",
                    "content": { "parts": [{ "text": bad_text }] }
                }]
            })
            .to_string();
            let http = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            s2.write_all(http.as_bytes())
                .expect("write rejected mock response");
        }
    });

    let env_file = temp_file_path("explore_gemini", "env");
    fs::write(
        &env_file,
        format!(
            "GEMINI_API_KEY=SYNTHETIC_EXPLORE_KEY_777\n\
             QA_AI_MODE=advisory\n\
             QA_AI_PROVIDER=gemini\n\
             QA_GEMINI_API_BASE=http://127.0.0.1:{mock_port}/v1beta\n"
        ),
    )
    .unwrap();

    let ai_ex1 = run_cli_with_clean_ai_env(
        &[
            "explore",
            "--max-actions",
            "2",
            "--ai",
            "configured",
            "--dotenv",
            env_file.to_str().unwrap(),
        ],
        Duration::from_secs(35),
    );
    assert!(ai_ex1.status.success());
    let ai_s1 = String::from_utf8_lossy(&ai_ex1.stdout);
    assert!(!ai_s1.contains("SYNTHETIC_EXPLORE_KEY_777"));
    let ai_r1 = parse_stdout_json(&ai_ex1);
    assert_eq!(ai_r1["ai_advisor"]["status"], "advised");
    assert_eq!(ai_r1["proposed_scenarios"].as_array().unwrap().len(), 1);
    assert_eq!(ai_r1["proposed_scenarios"][0]["id"], "PROP-NAV-001");
    assert_eq!(ai_r1["proposed_scenarios"][0]["approved"], false);
    assert_eq!(ai_r1["proposed_scenarios"][0]["approval_required"], true);

    let ai_ex2 = run_cli_with_clean_ai_env(
        &[
            "explore",
            "--max-actions",
            "1",
            "--ai",
            "configured",
            "--dotenv",
            env_file.to_str().unwrap(),
        ],
        Duration::from_secs(35),
    );
    assert!(ai_ex2.status.success());
    let ai_r2 = parse_stdout_json(&ai_ex2);
    assert_eq!(ai_r2["ai_advisor"]["status"], "invalid_model_output");
    assert!(ai_r2["proposed_scenarios"].as_array().unwrap().is_empty());

    let _ = fs::remove_file(&env_file);
    mock_server.join().expect("join mock gemini");

    // 4. Offline deterministic replay MUST FAIL on broken fixtures with zero AI calls:
    //    (a) `wrong_identity`: UI navigates to dashboard (`s8_wait_dashboard` passes),
    //        but independent `/__qa/identity` oracle (`s9_assert_oracle_identity`) FAILS!
    let wrong_id_out = run_cli_with_clean_ai_env(
        &[
            "run",
            "--builtin",
            "login-search",
            "--broken-mode",
            "wrong_identity",
        ],
        Duration::from_secs(45),
    );
    assert!(
        !wrong_id_out.status.success(),
        "wrong_identity broken fixture must fail replay"
    );
    let wrong_id_rep = parse_stdout_json(&wrong_id_out);
    assert_eq!(wrong_id_rep["aggregate_status"], "failed");
    assert_eq!(wrong_id_rep["zero_ai_calls"], true);
    assert_eq!(wrong_id_rep["cleanup_confirmed"], true);
    let wi_steps = wrong_id_rep["steps"].as_array().unwrap();
    let dash_step = wi_steps
        .iter()
        .find(|s| s["step_id"] == "s8_wait_dashboard")
        .unwrap();
    let id_step = wi_steps
        .iter()
        .find(|s| s["step_id"] == "s9_assert_oracle_identity")
        .unwrap();
    assert_eq!(dash_step["status"], "passed");
    assert_eq!(id_step["status"], "failed");

    //    (b) `broken_search`: login + identity oracle pass, but `s12_wait_customer_row` fails/errors!
    let broken_search_out = run_cli_with_clean_ai_env(
        &[
            "run",
            "--builtin",
            "login-search",
            "--broken-mode",
            "broken_search",
        ],
        Duration::from_secs(45),
    );
    assert!(
        !broken_search_out.status.success(),
        "broken_search fixture must fail replay"
    );
    let bs_rep = parse_stdout_json(&broken_search_out);
    assert_ne!(bs_rep["aggregate_status"], "passed");
    assert_eq!(bs_rep["zero_ai_calls"], true);
    assert_eq!(bs_rep["cleanup_confirmed"], true);
    let bs_steps = bs_rep["steps"].as_array().unwrap();
    let bs_id_step = bs_steps
        .iter()
        .find(|s| s["step_id"] == "s9_assert_oracle_identity")
        .unwrap();
    let bs_row_step = bs_steps
        .iter()
        .find(|s| s["step_id"] == "s12_wait_customer_row")
        .unwrap();
    assert_eq!(bs_id_step["status"], "passed");
    assert_ne!(bs_row_step["status"], "passed");

    let stop_out = run_cli_with_clean_ai_env(
        &["dev", "stop", "--run-id", &run_id],
        Duration::from_secs(15),
    );
    dev_guard.run_id = None;
    assert!(stop_out.status.success());
}
