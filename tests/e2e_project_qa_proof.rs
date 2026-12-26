use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use ui_automation::qa_workflow::{self, QaRequest};
use ui_automation::run_progress::RunProgress;

fn serve_static_dir(dir: PathBuf) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).expect("nonblocking");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let raw_path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let rel = raw_path
                        .split('?')
                        .next()
                        .unwrap_or("/")
                        .trim_start_matches('/');
                    let candidate = if rel.is_empty() {
                        dir.join("index.html")
                    } else {
                        dir.join(rel)
                    };
                    let target = if candidate.is_file() {
                        candidate
                    } else {
                        dir.join("index.html")
                    };
                    let (status, body, mime) = match std::fs::read(&target) {
                        Ok(bytes) => ("200 OK", bytes, content_type(&target)),
                        Err(_) => ("404 Not Found", b"not found".to_vec(), "text/plain"),
                    };
                    let header = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(&body);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
    });
    (format!("http://127.0.0.1:{}/", addr.port()), stop, handle)
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

fn print_evidence_summary(label: &str, dir: &str, verdict: &str) {
    println!("=== E2E {label} ===");
    println!("verdict: {verdict}");
    println!("evidence_dir: {dir}");
    let mcp_path = Path::new(dir).join("mcp-evidence.json");
    if let Ok(raw) = std::fs::read_to_string(&mcp_path)
        && let Ok(val) = serde_json::from_str::<Value>(&raw)
        && let Some(arr) = val["mcp_results"].as_array()
    {
        for item in arr {
            if item["tool"] == "router" {
                println!("router_decision: {}", item["result"]);
            } else if item["tool"] == "tool_decisions" {
                println!("tool_decisions: {}", item["result"]);
            } else if item["tool"] == "project_run_universal_qa" {
                println!("universal_qa_steps: {}", item["result"]["steps"]);
                println!("universal_qa_artifacts: {}", item["result"]["artifacts"]);
            }
        }
    }
}

#[test]
#[ignore = "requires local Chrome + ACP/cloud provider"]
fn e2e_studio_project_qa_fixtures_web_and_ask_spil() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures_dist = root.join("fixtures/web/dist");
    assert!(fixtures_dist.is_dir(), "fixtures/web/dist must exist");
    let ask_spil_root = PathBuf::from(r"E:\spil\Ask-SPIL");
    let ask_spil_dist = ask_spil_root.join(r"apps\web\dist");
    assert!(ask_spil_dist.is_dir(), "Ask-SPIL apps/web/dist must exist");

    // Run 1: fixtures/web via qa_workflow::run (Studio Project QA entry)
    let ws_fixture = ui_automation::workspace::register(&root.join("fixtures/web"))
        .expect("register fixtures/web");
    let ws_fixture_id = serde_json::to_value(&ws_fixture).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (url1, stop1, h1) = serve_static_dir(fixtures_dist);
    let progress1 = RunProgress::default();
    let res1 = qa_workflow::run(
        QaRequest {
            workspace_id: ws_fixture_id,
            prompt: "Test the main user flow of this project".into(),
            web: Some(json!({ "url": url1, "allow_writes": false })),
            base: None,
            head: None,
            history: vec![],
        },
        &progress1,
    );
    stop1.store(true, Ordering::Relaxed);
    let _ = h1.join();
    let wf1 = res1.expect("fixtures/web qa_workflow::run");
    let v1 = serde_json::to_string(&wf1).unwrap_or_default();
    let v1_val: Value = serde_json::from_str(&v1).unwrap_or(Value::Null);
    print_evidence_summary(
        "fixtures/web",
        v1_val["directory"].as_str().unwrap_or(""),
        v1_val["verdict"].as_str().unwrap_or(""),
    );

    // Run 2: Ask-SPIL web app (static dist only, backend isolated, disposable data)
    let ws_ask = ui_automation::workspace::register(&ask_spil_root).expect("register Ask-SPIL");
    let ws_ask_id = serde_json::to_value(&ws_ask).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (url2, stop2, h2) = serve_static_dir(ask_spil_dist);
    let progress2 = RunProgress::default();
    let res2 = qa_workflow::run(
        QaRequest {
            workspace_id: ws_ask_id,
            prompt: "Test the main user flow of this project".into(),
            web: Some(json!({ "url": url2, "allow_writes": false })),
            base: None,
            head: None,
            history: vec![],
        },
        &progress2,
    );
    stop2.store(true, Ordering::Relaxed);
    let _ = h2.join();
    let wf2 = res2.expect("Ask-SPIL qa_workflow::run");
    let v2 = serde_json::to_string(&wf2).unwrap_or_default();
    let v2_val: Value = serde_json::from_str(&v2).unwrap_or(Value::Null);
    print_evidence_summary(
        "Ask-SPIL",
        v2_val["directory"].as_str().unwrap_or(""),
        v2_val["verdict"].as_str().unwrap_or(""),
    );
}
