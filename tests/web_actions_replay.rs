use serde_json::{Value, json};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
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
        "qa_forge_s4_{prefix}_{}_{nanos}.{ext}",
        std::process::id()
    ))
}

fn run_cli_with_deadline(args: &[&str], deadline: Duration) -> Output {
    let mut cmd = Command::new(bin_path());
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("failed to spawn ui_automation");

    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let mut stderr_pipe = child.stderr.take().expect("piped stderr");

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

    let status = child.wait().expect("wait child");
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

fn assert_no_secrets(text: &str) {
    for secret in [
        "SYNTHETIC_VALID_PASS_2026",
        "SYNTHETIC_WRONG_PASS_0000",
        "SYNTHETIC_TEST_SECRET_VALUE",
    ] {
        assert!(
            !text.contains(secret),
            "secret marker '{secret}' leaked into output:\n{text}"
        );
    }
}

struct DevStopGuard {
    run_id: Option<String>,
}

impl Drop for DevStopGuard {
    fn drop(&mut self) {
        if let Some(ref id) = self.run_id {
            let _ =
                run_cli_with_deadline(&["dev", "stop", "--run-id", id], Duration::from_secs(15));
        }
    }
}

#[test]
fn run_cli_rejects_unapproved_scenario_before_launching_browser() {
    let sc_path = temp_file_path("unapproved_scenario", "json");
    let payload = json!({
        "schema_version": 1,
        "id": "UNAPPROVED-001",
        "version": 1,
        "fixture": "qa-forge-web-fixture",
        "approved": false,
        "deadline_ms": 10000,
        "steps": [
            { "id": "s1", "required": true, "op": { "kind": "attach" } }
        ]
    });
    fs::write(&sc_path, serde_json::to_vec_pretty(&payload).unwrap()).unwrap();

    let out = run_cli_with_deadline(
        &["run", "--scenario", sc_path.to_str().unwrap()],
        Duration::from_secs(5),
    );
    let _ = fs::remove_file(&sc_path);

    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("approved: false"));
}

#[test]
fn s4a_web_actions_form_matrix_secret_store_and_offline_replay_end_to_end() {
    let _lock = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // Rebuild fixture dist first so TypeScript + Vite production build stay verified.
    let build_out = run_cli_with_deadline(
        &[
            "dev",
            "build",
            "--profile",
            "web-dev",
            "--timeout-ms",
            "60000",
        ],
        Duration::from_secs(65),
    );
    assert!(
        build_out.status.success(),
        "fixture dev build failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&build_out.stdout),
        String::from_utf8_lossy(&build_out.stderr)
    );

    let start_out = run_cli_with_deadline(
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

    // 1. Built-in reviewed login + search scenario (`WEB-FORM-001`) with JSON + Markdown outputs.
    let out_json_path = temp_file_path("builtin_report", "json");
    let out_md_path = temp_file_path("builtin_report", "md");
    let replay_out = run_cli_with_deadline(
        &[
            "run",
            "--builtin",
            "login-search",
            "--output",
            out_json_path.to_str().unwrap(),
            "--report-md",
            out_md_path.to_str().unwrap(),
        ],
        Duration::from_secs(50),
    );
    let stdout_str = String::from_utf8_lossy(&replay_out.stdout);
    let stderr_str = String::from_utf8_lossy(&replay_out.stderr);
    assert_no_secrets(&stdout_str);
    assert_no_secrets(&stderr_str);
    assert!(
        replay_out.status.success(),
        "builtin login-search failed:\nstdout={stdout_str}\nstderr={stderr_str}"
    );

    let report = parse_stdout_json(&replay_out);
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["scenario_id"], "WEB-FORM-001");
    assert_eq!(report["aggregate_status"], "passed");
    assert_eq!(report["zero_ai_calls"], true);
    assert_eq!(report["cleanup_confirmed"], true);
    assert_eq!(report["profile_removed"], true);
    assert_eq!(report["debug_port_closed"], true);

    let steps = report["steps"].as_array().expect("steps");
    assert_eq!(steps.len(), 14);
    for st in steps {
        assert_eq!(st["status"], "passed", "step failed: {st}");
    }

    let md_raw = fs::read_to_string(&out_md_path).expect("read markdown report");
    assert_no_secrets(&md_raw);
    assert!(md_raw.contains("WEB-FORM-001"));
    assert!(md_raw.contains("zero-model deterministic replay=true"));
    let _ = fs::remove_file(&out_json_path);
    let _ = fs::remove_file(&out_md_path);

    // 2. Comprehensive form simulation matrix:
    //    - empty required username validation
    //    - wrong password rejected by UI + /__qa/identity oracle
    //    - valid login + TrackSince DOM state diff
    //    - Fill vs Type distinction (Fill leaves Keydowns: 0; Type + Enter increments Keydowns)
    //    - search with zero results (`search-empty`)
    //    - Unicode entry (`Café 日本語`) returning `customer-cafe-row`
    //    - Scroll + masked visual Capture
    let matrix_path = temp_file_path("form_matrix", "json");
    let matrix_scenario = json!({
        "schema_version": 1,
        "id": "WEB-FORM-MATRIX-002",
        "version": 1,
        "fixture": "qa-forge-web-fixture",
        "approved": true,
        "deadline_ms": 50000,
        "steps": [
            { "id": "m1_reset", "required": true, "op": { "kind": "reset", "broken_mode": null } },
            { "id": "m2_attach", "required": true, "op": { "kind": "attach" } },
            { "id": "m3_click_empty_user", "required": true, "op": {
                "kind": "click",
                "locator": { "kind": "test_id", "test_id": "sign-in" }
            }},
            { "id": "m4_wait_req_err", "required": true, "op": {
                "kind": "wait",
                "predicate": { "predicate": "visible", "locator": { "kind": "test_id", "test_id": "login-error" } }
            }},
            { "id": "m5_fill_user", "required": true, "op": {
                "kind": "fill",
                "locator": { "kind": "test_id", "test_id": "username" },
                "input": { "literal": "fixture-user" }
            }},
            { "id": "m6_fill_wrong_secret", "required": true, "op": {
                "kind": "fill",
                "locator": { "kind": "test_id", "test_id": "synthetic-secret" },
                "input": { "secret_ref": "fixture.wrong_password" }
            }},
            { "id": "m7_click_wrong_login", "required": true, "op": {
                "kind": "click",
                "locator": { "kind": "test_id", "test_id": "sign-in" }
            }},
            { "id": "m8_wait_invalid_err", "required": true, "op": {
                "kind": "wait",
                "predicate": {
                    "predicate": "accessible_name_contains",
                    "locator": { "kind": "test_id", "test_id": "login-error" },
                    "substring": "Sign-in rejected"
                }
            }},
            { "id": "m9_oracle_still_unauth", "required": true, "op": {
                "kind": "assert",
                "assertion": {
                    "check": "fixture_identity",
                    "expected_user": null,
                    "expected_authenticated": false
                }
            }},
            { "id": "m10_fill_good_secret", "required": true, "op": {
                "kind": "fill",
                "locator": { "kind": "test_id", "test_id": "synthetic-secret" },
                "input": { "secret_ref": "fixture.password" }
            }},
            { "id": "m11_click_good_login", "required": true, "op": {
                "kind": "click",
                "locator": { "kind": "test_id", "test_id": "sign-in" }
            }},
            { "id": "m12_wait_dash", "required": true, "op": {
                "kind": "wait",
                "predicate": { "predicate": "visible", "locator": { "kind": "test_id", "test_id": "dashboard-page" } }
            }},
            { "id": "m13_track_since_attach", "required": true, "op": {
                "kind": "track_since",
                "from_step_id": "m2_attach"
            }},
            { "id": "m14_fill_no_match", "required": true, "op": {
                "kind": "fill",
                "locator": { "kind": "test_id", "test_id": "search-input" },
                "input": { "literal": "NoSuchRecord999" }
            }},
            { "id": "m15_assert_fill_zero_keydowns", "required": true, "op": {
                "kind": "assert",
                "assertion": {
                    "check": "accessible_name_contains",
                    "locator": { "kind": "test_id", "test_id": "keydown-count" },
                    "expected_substring": "Keydowns: 0"
                }
            }},
            { "id": "m16_submit_empty_search", "required": true, "op": {
                "kind": "click",
                "locator": { "kind": "test_id", "test_id": "search-submit" }
            }},
            { "id": "m17_wait_search_empty", "required": true, "op": {
                "kind": "wait",
                "predicate": { "predicate": "visible", "locator": { "kind": "test_id", "test_id": "search-empty" } }
            }},
            { "id": "m18_clear_via_fill", "required": true, "op": {
                "kind": "fill",
                "locator": { "kind": "test_id", "test_id": "search-input" },
                "input": { "literal": "" }
            }},
            { "id": "m19_type_unicode", "required": true, "op": {
                "kind": "type",
                "locator": { "kind": "test_id", "test_id": "search-input" },
                "input": { "literal": "Café 日本語" }
            }},
            { "id": "m20_enter_unicode", "required": true, "op": {
                "kind": "press_key",
                "locator": { "kind": "test_id", "test_id": "search-input" },
                "key": "enter"
            }},
            { "id": "m21_wait_unicode_row", "required": true, "op": {
                "kind": "wait",
                "predicate": { "predicate": "visible", "locator": { "kind": "test_id", "test_id": "customer-cafe-row" } }
            }},
            { "id": "m22_scroll", "required": true, "op": {
                "kind": "scroll",
                "delta_x": 0.0,
                "delta_y": 80.0
            }},
            { "id": "m23_capture", "required": true, "op": { "kind": "capture" } },
            { "id": "m24_disabled_optional", "required": false, "op": {
                "kind": "click",
                "locator": { "kind": "test_id", "test_id": "disabled-action" }
            }},
            { "id": "m25_ambiguous_optional", "required": false, "op": {
                "kind": "click",
                "locator": { "kind": "role_and_name", "role": "button", "name": "Open" }
            }},
            { "id": "m26_close", "required": true, "op": { "kind": "close" } }
        ]
    });
    fs::write(
        &matrix_path,
        serde_json::to_vec_pretty(&matrix_scenario).unwrap(),
    )
    .unwrap();

    let matrix_out = run_cli_with_deadline(
        &["run", "--scenario", matrix_path.to_str().unwrap()],
        Duration::from_secs(55),
    );
    let _ = fs::remove_file(&matrix_path);
    let m_stdout = String::from_utf8_lossy(&matrix_out.stdout);
    assert_no_secrets(&m_stdout);
    assert!(
        matrix_out.status.success(),
        "matrix scenario failed:\nstdout={m_stdout}\nstderr={}",
        String::from_utf8_lossy(&matrix_out.stderr)
    );

    let m_rep = parse_stdout_json(&matrix_out);
    assert_eq!(m_rep["aggregate_status"], "passed");
    assert_eq!(m_rep["zero_ai_calls"], true);
    assert_eq!(m_rep["cleanup_confirmed"], true);
    let m_steps = m_rep["steps"].as_array().unwrap();
    let track_step = m_steps
        .iter()
        .find(|s| s["step_id"] == "m13_track_since_attach")
        .unwrap();
    assert_eq!(track_step["status"], "passed");
    assert!(track_step["detail"].as_str().unwrap().contains("added="));

    let cap_step = m_steps
        .iter()
        .find(|s| s["step_id"] == "m23_capture")
        .unwrap();
    assert_eq!(cap_step["status"], "passed");
    let artifacts = cap_step["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 2);
    for art in artifacts {
        let p = Path::new(art.as_str().unwrap());
        assert!(p.is_file());
        let _ = fs::remove_file(p);
    }

    let dis_step = m_steps
        .iter()
        .find(|s| s["step_id"] == "m24_disabled_optional")
        .unwrap();
    assert_eq!(dis_step["status"], "blocked");
    let amb_step = m_steps
        .iter()
        .find(|s| s["step_id"] == "m25_ambiguous_optional")
        .unwrap();
    assert_eq!(amb_step["status"], "blocked");

    // 3. Literal text into sensitive/redacted password input MUST be blocked (`SecretPolicyViolation`).
    let secret_violation_path = temp_file_path("secret_violation", "json");
    let violation_scenario = json!({
        "schema_version": 1,
        "id": "WEB-SECRET-BLOCK-003",
        "version": 1,
        "fixture": "qa-forge-web-fixture",
        "approved": true,
        "deadline_ms": 20000,
        "steps": [
            { "id": "v1_attach", "required": true, "op": { "kind": "attach" } },
            { "id": "v2_literal_on_password", "required": true, "op": {
                "kind": "fill",
                "locator": { "kind": "test_id", "test_id": "synthetic-secret" },
                "input": { "literal": "DO_NOT_ALLOW_LITERAL_SECRET" }
            }},
            { "id": "v3_close", "required": true, "op": { "kind": "close" } }
        ]
    });
    fs::write(
        &secret_violation_path,
        serde_json::to_vec_pretty(&violation_scenario).unwrap(),
    )
    .unwrap();

    let viol_out = run_cli_with_deadline(
        &["run", "--scenario", secret_violation_path.to_str().unwrap()],
        Duration::from_secs(30),
    );
    let _ = fs::remove_file(&secret_violation_path);
    assert!(!viol_out.status.success());
    let viol_stdout = String::from_utf8_lossy(&viol_out.stdout);
    assert!(!viol_stdout.contains("DO_NOT_ALLOW_LITERAL_SECRET"));
    let viol_rep = parse_stdout_json(&viol_out);
    assert_eq!(viol_rep["aggregate_status"], "incomplete");
    assert_eq!(viol_rep["cleanup_confirmed"], true);
    assert_eq!(viol_rep["steps"][1]["status"], "blocked");
    assert_eq!(viol_rep["steps"][2]["status"], "not_run");

    // Stop dev fixture cleanly.
    let stop_out = run_cli_with_deadline(
        &["dev", "stop", "--run-id", &run_id],
        Duration::from_secs(15),
    );
    dev_guard.run_id = None;
    assert!(stop_out.status.success());
}
