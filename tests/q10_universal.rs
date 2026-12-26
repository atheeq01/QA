use serde_json::json;
use ui_automation::{
    mcp_tools::{McpGroup, McpScope, call_tool},
    runtime, workspace,
    workspace::report_knowledge::{ReportKind, import_report},
};

#[test]
fn reservation_scope() {
    if std::env::var_os("QA_Q10_CHILD").is_none() {
        return capture();
    }
    ui_automation::agent::provider::set_studio_provider_override(
        ui_automation::agent::provider::ProviderKind::LocalModel,
        Some("fixture".into()),
        None,
        false,
    );
    let root = std::env::temp_dir().join(format!(
        "qa10-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(root.join("src")).unwrap();
    runtime::set_host_data_root(&root.join("data")).unwrap();
    std::fs::write(root.join("src/Form.jsx"),"export function Panel(){return <div><button>Create user</button><button>Create reservation</button></div>}").unwrap();
    std::fs::write(
        root.join("openapi.json"),
        r#"{"paths":{"/reservation":{"get":{},"post":{}},"/users":{"get":{}}}}"#,
    )
    .unwrap();
    let id = serde_json::to_value(workspace::register(&root).unwrap()).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    import_report(
        &id,
        "policy.md",
        ReportKind::BusinessAnalysis,
        "Reservation requires a signed waiver.",
        false,
    )
    .unwrap();
    import_report(
        &id,
        "scenario.md",
        ReportKind::UserStories,
        "Reservation confirmation must show a reference.",
        false,
    )
    .unwrap();
    let result = call_tool(
        McpGroup::Full,
        McpScope::Qa,
        "project_plan_cases",
        &json!({"workspace_id":id,"question":"Test create reservation"}),
    )
    .unwrap();
    let cases = result["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    assert!(cases.iter().all(|case| {
        case["title"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("reservation")
    }));
    assert!(!result.to_string().contains("signed waiver"));
    let req = ui_automation::qa_workflow::QaRequest {
        workspace_id: id.clone(),
        prompt: "Draft test cases for reservation and GET /reservation".into(),
        web: None,
        base: None,
        head: None,
        history: vec![],
    };
    let workflow = ui_automation::qa_workflow::run(req, &Default::default()).unwrap();
    let chat = "11111111-1111-4111-8111-111111111111";
    use ui_automation::qa_catalog::conversations as conv;
    let first = "test the create reservation button";
    let seq = conv::begin(Some(&id), chat, first).unwrap().sequence;
    conv::record_workflow(&id, chat, seq, &workflow, first, json!({})).unwrap();
    conv::finish(Some(&id), chat, seq, json!({"text":"done"}), None).unwrap();
    let next = conv::begin(Some(&id), chat, "now submit the reservation").unwrap();
    assert!(!next.execute);
    assert!(
        next.follow_up.unwrap()["compose"]
            .as_str()
            .unwrap()
            .contains(first)
    );
}
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
fn capture() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let root = std::env::temp_dir().join(format!(
        "qa-q10-wire-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "reservation_scope", "--nocapture"])
        .env("QA_Q10_CHILD", &root)
        .env(
            "QA_LOCAL_API_BASE",
            format!("http://{}/v1", listener.local_addr().unwrap()),
        )
        .env("QA_AI_TIMEOUT_SECONDS", "5")
        .spawn()
        .unwrap();
    let mut requests = Vec::new();
    let started = std::time::Instant::now();
    let status = loop {
        match listener.accept() {
            Ok((stream, _)) => requests.push(handle_request(stream)),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("{error}"),
        }
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(30) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("Report acceptance child exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success());
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().any(|body| {
        let request: serde_json::Value = serde_json::from_str(body).unwrap();
        let prompt = request["messages"][1]["content"].as_str().unwrap();
        prompt.contains("GET /reservation (openapi.json)")
            && !prompt.contains("POST /reservation (openapi.json)")
            && !prompt.contains("GET /users (openapi.json)")
    }));
}

fn handle_request(mut stream: TcpStream) -> String {
    let _ = stream.set_nonblocking(false);
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("POST /v1/chat/completions "));
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = Some(value.trim().parse().unwrap());
        }
    }
    let mut bytes = vec![0; length.unwrap()];
    reader.read_exact(&mut bytes).unwrap();
    let body = String::from_utf8(bytes).unwrap();
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let prompt = v["messages"][1]["content"].as_str().unwrap();
    assert!(
        prompt.contains("signed waiver") && prompt.contains("show a reference"),
        "{prompt}"
    );
    assert!(prompt.contains("Source walkthrough") && prompt.len() < 16000);
    let content = if v["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("scenario drafts")
    {
        r#"[{"title":"Reservation","steps":["Check waiver"],"expected":"Reference"}]"#
    } else {
        r#"{"steps":[]}"#
    };
    let response=json!({"choices":[{"message":{"role":"assistant","content":content},"finish_reason":"stop"}]}).to_string();
    write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len()).unwrap();
    body
}
