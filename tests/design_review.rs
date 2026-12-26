use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::Duration;

static PORT_4173_LOCK: Mutex<()> = Mutex::new(());
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_ui_automation")
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("qa_forge_s3_{prefix}_{pid}_{seq}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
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
            panic!("captured cli {args:?} did not close stdout/stderr within {deadline:?}");
        }
    }

    let status = child.wait().expect("wait on ui_automation");
    let stdout = out_thread.join().expect("join stdout reader");
    let stderr = err_thread.join().expect("join stderr reader");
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
            "expected valid JSON on stdout, got error: {err}\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

struct DevStopGuard {
    run_id: Option<String>,
}

impl Drop for DevStopGuard {
    fn drop(&mut self) {
        if let Some(ref run_id) = self.run_id {
            let _ = run_cli_with_deadline(
                &["dev", "stop", "--run-id", run_id],
                Duration::from_secs(15),
            );
        }
    }
}

fn read_complete_http_request(stream: &mut TcpStream) -> String {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut expected_total: Option<usize> = None;

    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if expected_total.is_none()
                    && let Some(sep) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&buf[..sep]);
                    let content_len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    expected_total = Some(sep + 4 + content_len);
                }
                if let Some(total) = expected_total
                    && buf.len() >= total
                {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[test]
fn design_cli_rejects_unknown_flags_and_invalid_ai_modes() {
    let out1 = run_cli_with_deadline(
        &["design", "--url", "https://example.com"],
        Duration::from_secs(5),
    );
    assert!(!out1.status.success());

    let out2 = run_cli_with_deadline(&["design", "--ai", "openai"], Duration::from_secs(5));
    assert!(!out2.status.success());

    let out3 = run_cli_with_deadline(&["design", "--timeout-ms", "50"], Duration::from_secs(5));
    assert!(!out3.status.success());
}

#[test]
fn design_cli_fails_cleanly_when_fixture_server_is_not_running() {
    let _guard = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if TcpStream::connect("127.0.0.1:4173").is_ok() {
        panic!("port 4173 is unexpectedly occupied before negative design CLI test");
    }

    let out = run_cli_with_deadline(
        &["design", "--ai", "disabled", "--timeout-ms", "6000"],
        Duration::from_secs(20),
    );
    assert!(
        !out.status.success(),
        "design CLI must fail when fixture server is down"
    );
    let report = parse_stdout_json(&out);
    assert_eq!(report["url"], "http://127.0.0.1:4173/");
    assert!(report["design_review"].is_null());
    assert_eq!(report["cleanup_confirmed"], true);
    assert_eq!(report["profile_removed"], true);
    assert_eq!(report["debug_port_closed"], true);
}

#[test]
fn design_cli_offline_rules_denied_egress_and_mock_gemini_with_redacted_crop() {
    let _lock = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = TempDir::new("e2e");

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
        "dev start failed: stdout={} stderr={}",
        String::from_utf8_lossy(&start_out.stdout),
        String::from_utf8_lossy(&start_out.stderr)
    );
    let dev_state = parse_stdout_json(&start_out);
    let run_id = dev_state["run_id"].as_str().expect("run_id").to_string();
    let mut dev_guard = DevStopGuard {
        run_id: Some(run_id.clone()),
    };

    // 1. Offline rules-only run (`--ai disabled`): no .env or API key needed.
    let offline_json_path = temp.path.join("offline_report.json");
    let offline_out = run_cli_with_deadline(
        &[
            "design",
            "--ai",
            "disabled",
            "--timeout-ms",
            "20000",
            "--output",
            offline_json_path.to_str().unwrap(),
        ],
        Duration::from_secs(30),
    );
    assert!(
        offline_out.status.success(),
        "offline design failed: stdout={} stderr={}",
        String::from_utf8_lossy(&offline_out.stdout),
        String::from_utf8_lossy(&offline_out.stderr)
    );
    assert!(offline_json_path.is_file());

    let raw_offline = fs::read_to_string(&offline_json_path).expect("read offline report");
    assert!(!raw_offline.contains("SYNTHETIC_TEST_SECRET_VALUE"));
    assert!(!raw_offline.contains("synthetic-secret"));

    let offline_report: Value = serde_json::from_str(&raw_offline).expect("parse offline json");
    assert_eq!(offline_report["status"], "ready");
    assert_eq!(offline_report["cleanup_confirmed"], true);

    let review = &offline_report["design_review"];
    assert_eq!(review["schema_version"], 1);
    assert_eq!(review["ai_advisor"]["status"], "disabled");
    assert_eq!(review["ai_advisor"]["calls_made"], 0);
    assert_eq!(review["ai_advisor"]["egress_used"], false);
    assert!(
        review["counts"]["redacted_controls_excluded"]
            .as_u64()
            .is_some_and(|n| n >= 1)
    );
    assert!(
        review["palette"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty())
    );

    let findings = review["measured_findings"]
        .as_array()
        .expect("measured_findings array");
    // Seeded low-contrast defect on `contrast-defect` must be detected deterministically.
    let contrast_defect = findings
        .iter()
        .find(|f| {
            f["element_ref"] == "contrast-defect"
                && f["category"] == "contrast"
                && f["status"] == "measured_violation"
        })
        .expect("seeded contrast-defect violation must be detected offline");
    let defect_id = contrast_defect["id"]
        .as_str()
        .expect("defect id")
        .to_string();

    // Transparent backdrop uncertainty must be explicitly labeled.
    assert!(
        findings.iter().any(|f| {
            f["status"] == "uncertain"
                && f["uncertainty"]
                    .as_str()
                    .is_some_and(|u| !u.trim().is_empty())
        }),
        "expected at least one explicitly labeled uncertain finding"
    );

    // 2. Denied cloud egress (`QA_AI_MODE=advisory`, `QA_AI_ALLOW_CLOUD=false`):
    //    zero cloud calls, secret never leaked, deterministic findings preserved.
    let denied_env = temp.path.join("denied.env");
    let denied_secret = "SYNTHETIC_DENIED_GEMINI_KEY_8822";
    fs::write(
        &denied_env,
        format!(
            "GEMINI_API_KEY={denied_secret}\nQA_AI_PROVIDER=gemini\nQA_AI_MODE=advisory\nQA_AI_ALLOW_CLOUD=false\n"
        ),
    )
    .expect("write denied.env");

    let denied_out = run_cli_with_deadline(
        &[
            "design",
            "--ai",
            "configured",
            "--dotenv",
            denied_env.to_str().unwrap(),
            "--timeout-ms",
            "20000",
        ],
        Duration::from_secs(30),
    );
    assert!(
        denied_out.status.success(),
        "denied egress must still succeed with offline rules report preserved: stderr={}",
        String::from_utf8_lossy(&denied_out.stderr)
    );
    let denied_stdout = String::from_utf8_lossy(&denied_out.stdout);
    let denied_stderr = String::from_utf8_lossy(&denied_out.stderr);
    assert!(!denied_stdout.contains(denied_secret));
    assert!(!denied_stderr.contains(denied_secret));

    let denied_json = parse_stdout_json(&denied_out);
    assert_eq!(
        denied_json["design_review"]["ai_advisor"]["status"],
        "denied_egress"
    );
    assert_eq!(denied_json["design_review"]["ai_advisor"]["calls_made"], 0);
    assert!(
        denied_json["design_review"]["measured_findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["element_ref"] == "contrast-defect" && f["status"] == "measured_violation"),
        "denied egress must preserve deterministic contrast-defect finding"
    );

    // 3. Mock loopback Gemini endpoint with authorized redacted crop (`QA_AI_ALLOW_REDACTED_CROPS=true`).
    let mock_listener = TcpListener::bind("127.0.0.1:0").expect("bind mock Gemini server");
    let mock_port = mock_listener.local_addr().unwrap().port();
    let mock_secret = "SYNTHETIC_LOOPBACK_GEMINI_KEY_5566";
    let expected_finding_ref = format!("finding:{defect_id}");

    let server_handle = thread::spawn(move || {
        let (mut stream, _) = mock_listener.accept().expect("accept Gemini request");
        let raw_req = read_complete_http_request(&mut stream);
        assert!(
            raw_req.contains("POST /v1beta/models/gemini-3.5-flash-lite:generateContent"),
            "unexpected request path: {raw_req}"
        );
        assert!(
            raw_req.contains(&format!("x-goog-api-key: {mock_secret}")),
            "missing x-goog-api-key header"
        );
        assert!(!raw_req.contains("SYNTHETIC_TEST_SECRET_VALUE"));
        assert!(!raw_req.contains("synthetic-secret"));
        assert!(
            raw_req.contains("\"mimeType\":\"image/png\""),
            "expected authorized masked PNG crop inlineData in Gemini request"
        );

        let advice_payload = serde_json::json!({
            "suggestions": [
                {
                    "element_ref": "contrast-defect",
                    "evidence_refs": [expected_finding_ref, "style:contrast-defect:color", "artifact:screenshot"],
                    "observed_issue": "Helper text #D7D9D7 has 1.42:1 contrast against #FFFFFF card background",
                    "proposed_change": "Update .low-contrast color token to #475569 for >= 7:1 AA/AAA readability",
                    "reason": "Ensures legibility while preserving secondary visual hierarchy below h1",
                    "confidence": 0.93,
                    "review_required": true
                }
            ]
        })
        .to_string();

        let gemini_resp = serde_json::json!({
            "candidates": [
                {
                    "finishReason": "STOP",
                    "content": {
                        "parts": [
                            { "text": advice_payload }
                        ]
                    }
                }
            ],
            "usageMetadata": {
                "promptTokenCount": 520,
                "candidatesTokenCount": 88
            }
        })
        .to_string();

        let http_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            gemini_resp.len(),
            gemini_resp
        );
        stream
            .write_all(http_resp.as_bytes())
            .expect("write mock Gemini response");
        let _ = stream.flush();
    });

    let mock_env = temp.path.join("mock_gemini.env");
    fs::write(
        &mock_env,
        format!(
            "GEMINI_API_KEY={mock_secret}\nQA_AI_PROVIDER=gemini\nQA_GEMINI_MODEL=gemini-2.5-flash\nQA_GEMINI_API_BASE=http://127.0.0.1:{mock_port}/v1beta\nQA_AI_MODE=advisory\nQA_AI_ALLOW_CLOUD=false\nQA_AI_ALLOW_REDACTED_CROPS=true\n"
        ),
    )
    .expect("write mock_gemini.env");

    let advised_out = run_cli_with_deadline(
        &[
            "design",
            "--ai",
            "configured",
            "--dotenv",
            mock_env.to_str().unwrap(),
            "--timeout-ms",
            "20000",
        ],
        Duration::from_secs(30),
    );
    server_handle.join().expect("join mock Gemini server");

    assert!(
        advised_out.status.success(),
        "mock Gemini design failed: stdout={} stderr={}",
        String::from_utf8_lossy(&advised_out.stdout),
        String::from_utf8_lossy(&advised_out.stderr)
    );
    let advised_stdout = String::from_utf8_lossy(&advised_out.stdout);
    assert!(!advised_stdout.contains(mock_secret));
    assert!(!advised_stdout.contains("SYNTHETIC_TEST_SECRET_VALUE"));

    let advised_json = parse_stdout_json(&advised_out);
    let adv_review = &advised_json["design_review"];
    assert_eq!(adv_review["ai_advisor"]["status"], "advised");
    assert_eq!(adv_review["ai_advisor"]["provider"], "gemini");
    assert_eq!(adv_review["ai_advisor"]["model"], "gemini-3.5-flash-lite");
    assert_eq!(adv_review["ai_advisor"]["crop_attached"], true);
    assert_eq!(adv_review["ai_advisor"]["calls_made"], 1);
    assert_eq!(adv_review["ai_advisor"]["input_tokens"], 520);
    assert_eq!(adv_review["ai_advisor"]["output_tokens"], 88);

    let suggestions = adv_review["ai_suggestions"]
        .as_array()
        .expect("ai_suggestions array");
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0]["element_ref"], "contrast-defect");
    assert_eq!(suggestions[0]["review_required"], true);
    assert_eq!(suggestions[0]["kind"], "subjective_ai_recommendation");

    let stop_out = run_cli_with_deadline(
        &["dev", "stop", "--run-id", &run_id],
        Duration::from_secs(15),
    );
    assert!(stop_out.status.success(), "dev stop failed");
    dev_guard.run_id = None;

    // Verify cleanup for the profiles created by this test.
    let browser_data_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".qa-data")
        .join("browser");
    for report in [&offline_report, &denied_json, &advised_json] {
        let browser_run = report["run_id"].as_str().expect("browser run ID");
        assert_eq!(report["profile_removed"], true);
        assert!(
            !browser_data_dir.join(browser_run).exists(),
            "profile remains after design run {browser_run}"
        );
    }
}
