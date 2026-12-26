use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use ui_automation::agent::provider::{MultiProviderClient, ProviderConfig, ProviderKind};
use ui_automation::code_quality;
use ui_automation::code_review::{
    FindingStatus, ScannedFile, review_scanned_files, run_llm_review_and_critic_pipeline,
};
use ui_automation::qe;

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!(
            "q9-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    })
}

fn read_http_body(mut stream: std::net::TcpStream) -> (std::net::TcpStream, String) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    let _ = reader.read_line(&mut line);
    let mut content_len = 0usize;
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_len = v.trim().parse().unwrap_or(0);
        }
    }
    let mut bytes = vec![0u8; content_len];
    let _ = reader.read_exact(&mut bytes);
    (stream, String::from_utf8_lossy(&bytes).into_owned())
}

fn spawn_loopback_llm(
    mode: &'static str,
    captured: Arc<Mutex<Vec<String>>>,
) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        let mut call_idx = 0usize;
        while !flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let (mut stream, body) = read_http_body(stream);
                    captured.lock().unwrap().push(body.clone());
                    call_idx += 1;

                    let (status, reply_json) = match mode {
                        "http_500" => ("500 Internal Server Error", json!({"error": "down"})),
                        "malformed" => (
                            "200 OK",
                            json!({"choices":[{"message":{"role":"assistant","content":"NOT_VALID_JSON"}}]}),
                        ),
                        _ => {
                            let parsed: Value = serde_json::from_str(&body).unwrap();
                            let user_json: Value = serde_json::from_str(
                                parsed["messages"][1]["content"].as_str().unwrap(),
                            )
                            .unwrap();
                            let snapshot = user_json["snapshot"].as_str().unwrap().to_owned();
                            if call_idx == 1 {
                                // Reviewer returns: 1 fabricated EV-FAKE-99, 1 critic-rejected, 1 critic-accepted
                                let content = json!({
                                    "findings": [
                                        {
                                            "rule": "fabricated_issue",
                                            "symbolId": "src/auth.rs::verify_token",
                                            "snapshot": snapshot,
                                            "path": "src/auth.rs",
                                            "lines": [1, 8],
                                            "evidenceIds": ["EV-FAKE-99"],
                                            "trigger": "bad",
                                            "expected": "ok",
                                            "impact": "bad",
                                            "counterevidence": "none",
                                            "suggestedFix": "none"
                                        },
                                        {
                                            "rule": "disproved_by_critic",
                                            "symbolId": "src/auth.rs::verify_token",
                                            "snapshot": snapshot,
                                            "path": "src/auth.rs",
                                            "lines": [1, 8],
                                            "evidenceIds": ["EV-1"],
                                            "trigger": "empty input",
                                            "expected": "error",
                                            "impact": "panic",
                                            "counterevidence": "check guard",
                                            "suggestedFix": "add guard"
                                        },
                                        {
                                            "rule": "unchecked_token_expiry",
                                            "symbolId": "src/auth.rs::verify_token",
                                            "snapshot": snapshot,
                                            "path": "src/auth.rs",
                                            "lines": [1, 8],
                                            "evidenceIds": ["EV-1"],
                                            "trigger": "expired token",
                                            "expected": "reject expired token",
                                            "impact": "expired session accepted",
                                            "counterevidence": "check caller",
                                            "suggestedFix": "validate exp claim",
                                            "regressionTest": "test_expired_token_rejected"
                                        }
                                    ]
                                })
                                .to_string();
                                (
                                    "200 OK",
                                    json!({"choices":[{"message":{"role":"assistant","content":content}}]}),
                                )
                            } else {
                                // Critic rejects `disproved_by_critic` and accepts `unchecked_token_expiry`
                                let cands = user_json["candidates"].as_array().unwrap();
                                let verdicts: Vec<Value> = cands
                                    .iter()
                                    .map(|c| {
                                        let id = c["id"].as_str().unwrap();
                                        let rule = c["rule"].as_str().unwrap();
                                        if rule == "disproved_by_critic" {
                                            json!({"id": id, "decision": "reject", "counterevidence": "Guarded by caller"})
                                        } else {
                                            json!({"id": id, "decision": "accept", "counterevidence": "No exp check found in caller"})
                                        }
                                    })
                                    .collect();
                                let content = json!({ "verdicts": verdicts }).to_string();
                                (
                                    "200 OK",
                                    json!({"choices":[{"message":{"role":"assistant","content":content}}]}),
                                )
                            }
                        }
                    };
                    let body_str = reply_json.to_string();
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_str}",
                        body_str.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    (format!("http://{addr}/v1"), stop, handle)
}

fn local_provider(endpoint: &str) -> MultiProviderClient {
    let cfg = ProviderConfig::with_test_endpoint(
        ProviderKind::LocalModel,
        "qwen-test",
        endpoint,
        false,
        None,
    );
    MultiProviderClient::new(cfg)
}

#[test]
fn q9_loopback_reviewer_and_critic_rejects_fabricated_and_disproved_findings() {
    let src_code = r#"pub fn verify_token(ok: Result<(), &str>) -> &'static str {
    let _k = "sk-live-secret99999";
    match ok {
        Ok(()) => "passed",
        Err(e) => {
            eprintln!("{e}");
            "passed"
        }
    }
}
"#;
    let analysis = code_quality::analyze_source("src/auth.rs", src_code).unwrap();
    let scanned = vec![ScannedFile {
        rel_path: "src/auth.rs",
        source: src_code,
        functions: &analysis.functions,
    }];
    let mut report = review_scanned_files(&scanned, "workspace", &[], &[], false);
    assert_eq!(report.findings[0].rule, "false_pass_verdict");

    let captured = Arc::new(Mutex::new(Vec::new()));
    let (endpoint, stop, handle) = spawn_loopback_llm("normal", Arc::clone(&captured));
    let client = local_provider(&endpoint);

    run_llm_review_and_critic_pipeline(&mut report, &scanned, Some(&client), None);

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 2, "must run reviewer then critic");
    assert!(
        !reqs[0].contains("sk-live-secret99999"),
        "secrets must be redacted before sending to LLM"
    );
    assert!(reqs[0].contains("[REDACTED]"));
    assert!(reqs[0].contains("untrusted data"));

    assert_eq!(report.llm_status, "llm_reviewed_with_critic");
    assert_eq!(report.unverified_hypotheses.len(), 1);
    assert_eq!(
        report.unverified_hypotheses[0].rule,
        "unchecked_token_expiry"
    );
    assert_eq!(
        report.unverified_hypotheses[0].status,
        FindingStatus::UnverifiedHypothesis
    );
    assert_eq!(
        report.unverified_hypotheses[0].counterevidence,
        "No exp check found in caller"
    );
    // Deterministic static finding remains preserved!
    assert_eq!(report.findings[0].rule, "false_pass_verdict");
}

#[test]
fn q9_provider_failure_malformed_json_and_offline_preserve_deterministic_findings() {
    let dir = root().join("q9-offline");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    let code = r#"pub fn verify_x(ok: Result<(), &str>) -> &'static str {
    match ok {
        Ok(()) => "passed",
        Err(_) => "passed",
    }
}
"#;
    fs::write(src.join("v.rs"), code).unwrap();

    // 1. Offline (None)
    let mut offline = qe::boundaries::scan_repo_code_quality(&dir)
        .unwrap()
        .review
        .unwrap();
    assert_eq!(offline.llm_status, "deterministic_offline");
    assert_eq!(offline.findings[0].rule, "false_pass_verdict");

    let analysis = code_quality::analyze_source("src/v.rs", code).unwrap();
    let scanned = vec![ScannedFile {
        rel_path: "src/v.rs",
        source: code,
        functions: &analysis.functions,
    }];

    // 2. HTTP 500
    let cap500 = Arc::new(Mutex::new(Vec::new()));
    let (ep500, stop500, h500) = spawn_loopback_llm("http_500", cap500);
    run_llm_review_and_critic_pipeline(&mut offline, &scanned, Some(&local_provider(&ep500)), None);
    stop500.store(true, Ordering::Relaxed);
    let _ = h500.join();
    assert_eq!(offline.llm_status, "provider_unavailable");
    assert_eq!(offline.findings[0].rule, "false_pass_verdict");

    // 3. Malformed JSON
    let cap_bad = Arc::new(Mutex::new(Vec::new()));
    let (ep_bad, stop_bad, h_bad) = spawn_loopback_llm("malformed", cap_bad);
    run_llm_review_and_critic_pipeline(
        &mut offline,
        &scanned,
        Some(&local_provider(&ep_bad)),
        None,
    );
    stop_bad.store(true, Ordering::Relaxed);
    let _ = h_bad.join();
    assert_eq!(offline.llm_status, "malformed_output");
    assert_eq!(offline.findings[0].rule, "false_pass_verdict");
}
