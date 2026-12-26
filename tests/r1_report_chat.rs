use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use ui_automation::{
    agent::{
        ChatIntent, chat_intent_with_context,
        provider::{ProviderKind, set_studio_provider_override},
    },
    qa_catalog::conversations,
    run_progress::RunProgress,
    workspace::{
        self,
        report_knowledge::{ReportKind, ReportSummary, import_report},
    },
};

const QUESTION: &str = "How long do I have to return an Asterplum purchase?";
const ALPHA_CHAT: &str = "11111111-1111-4111-8111-111111111111";
const BETA_CHAT: &str = "22222222-2222-4222-8222-222222222222";

#[test]
fn r1_workspace_report_turns() {
    if std::env::var_os("QA_R1_TEST_ROOT").is_some() {
        run_acceptance();
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let root = std::env::temp_dir().join(format!(
        "qa-r1-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "r1_workspace_report_turns", "--nocapture"])
        .env("QA_R1_TEST_ROOT", &root)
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
    assert_eq!(requests, ["answer", "draft"], "A05–A06 wire requests");
    eprintln!(
        "A05–A06 loopback requests={} tasks={requests:?}",
        requests.len()
    );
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
    assert!(body.contains("VIOLET731"));
    assert!(!body.contains("OLD030") && !body.contains("AMBER921"));
    let body: Value = serde_json::from_str(&body).unwrap();
    assert!(body["tools"].as_array().is_none_or(Vec::is_empty));
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    let payload: Value = serde_json::from_str(messages[1]["content"].as_str().unwrap()).unwrap();
    assert!(!payload["question"].as_str().unwrap().contains("VIOLET731"));
    let excerpts = payload["excerpts"].as_array().unwrap();
    assert_eq!(excerpts.len(), 1);
    assert_eq!(excerpts[0]["id"], 1);
    let rule = excerpts[0]["text"].as_str().unwrap();
    let day: u32 = rule
        .split_once("through day ")
        .unwrap()
        .1
        .split('.')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(rule.contains("Later requests are rejected."));
    let task = payload["task"].as_str().unwrap();
    let answer = if task == "draft" {
        format!(
            "Day {}: accept. Day {day}: accept. Day {}: reject.",
            day - 1,
            day + 1
        )
    } else {
        format!("Eligible through day {day}.")
    };
    let content = json!({ "answer": answer, "citations": [1] }).to_string();
    let response = json!({"choices":[{"message":{"role":"assistant","content": content},"finish_reason":"stop"}]}).to_string();
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
    task.into()
}

fn report_turn(
    workspace: &str,
    chat: &str,
    question: &str,
    route: ChatIntent,
    model_calls: u32,
) -> ReportSummary {
    let started = std::time::Instant::now();
    let turn = conversations::begin(Some(workspace), chat, question).unwrap();
    assert_eq!(turn.route, route, "{question}");
    assert!(turn.follow_up.is_none());
    assert!(conversations::claim_workflow_turn(workspace, chat, turn.sequence).is_err());
    let progress = RunProgress::default();
    progress
        .bind_provider_conversation(turn.provider_scope)
        .unwrap();
    let summary =
        conversations::answer_report_turn(workspace, chat, turn.sequence, false, &progress)
            .unwrap();
    let snapshot = progress.snapshot();
    assert_eq!(snapshot.model_requests, model_calls, "{question}");
    assert!(
        snapshot
            .events
            .iter()
            .all(|event| !serde_json::to_string(event).unwrap().contains("tool"))
    );
    conversations::finish(
        Some(workspace),
        chat,
        turn.sequence,
        json!({"text": summary.answer, "reports": summary.reports, "localEvidence": true}),
        None,
    )
    .unwrap();
    let citations: Vec<_> = summary
        .reports
        .iter()
        .map(|hit| format!("{}:{}–{}", hit.sha256, hit.start_line, hit.end_line))
        .collect();
    eprintln!(
        "{question:?} route={route:?} citations={citations:?} model_requests={} workflow_claim=denied elapsed_ms={}",
        snapshot.model_requests,
        started.elapsed().as_millis()
    );
    summary
}

fn run_acceptance() {
    let root = std::path::PathBuf::from(std::env::var_os("QA_R1_TEST_ROOT").unwrap());
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    ui_automation::runtime::set_host_data_root(&data).unwrap();
    let alpha = root.join("alpha");
    let beta = root.join("beta");
    std::fs::create_dir_all(&alpha).unwrap();
    std::fs::create_dir_all(&beta).unwrap();
    let register = |path: &std::path::Path| {
        serde_json::to_value(workspace::register(path).unwrap()).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let alpha = register(&alpha);
    let beta = register(&beta);
    let import = |id, body| {
        import_report(id, "refund.md", ReportKind::BusinessAnalysis, body, false).unwrap()
    };
    import(
        &alpha,
        "# Asterplum returns\nAsterplum purchases qualify for a refund through day 30. Reference OLD030.",
    );
    let current = import(
        &alpha,
        "# Asterplum returns\nAsterplum purchases qualify for a refund through day 7. Later requests are rejected. Reference VIOLET731.",
    );
    import(
        &beta,
        "# Asterplum returns\nAsterplum purchases qualify for a refund through day 21. Reference AMBER921.",
    );
    import_report(
        &alpha,
        "warehouse.md",
        ReportKind::Other,
        "Warehouse stock count is 150.",
        false,
    )
    .unwrap();

    set_studio_provider_override(
        ProviderKind::LocalModel,
        Some("r1-fixture".into()),
        None,
        false,
    );
    let answer = report_turn(&alpha, ALPHA_CHAT, QUESTION, ChatIntent::Report, 1);
    assert!(answer.answer.starts_with("Eligible through day 7."), "A01");
    let draft = report_turn(
        &alpha,
        ALPHA_CHAT,
        "Draft tests for that rule",
        ChatIntent::ReportDraft,
        1,
    );
    assert!(
        draft
            .answer
            .contains("Day 6: accept. Day 7: accept. Day 8: reject."),
        "A04"
    );
    assert_eq!(draft.reports[0].sha256, current.sha256);
    for hit in [&answer.reports[0], &draft.reports[0]] {
        assert_eq!((hit.start_line, hit.end_line), (2, 2));
        assert_eq!(hit.sha256, current.sha256);
    }
    set_studio_provider_override(ProviderKind::Gemini, Some("no-egress".into()), None, false);
    let search = report_turn(
        &alpha,
        ALPHA_CHAT,
        "/reports Asterplum",
        ChatIntent::Report,
        0,
    );
    assert_eq!(search.reports[0].sha256, current.sha256, "A01 explicit");
    assert_eq!(
        (search.reports[0].start_line, search.reports[0].end_line),
        (2, 2)
    );
    let revoked = report_turn(
        &alpha,
        ALPHA_CHAT,
        "Explain that rule",
        ChatIntent::Report,
        0,
    );
    assert!(revoked.answer.contains("VIOLET731"), "A06 local evidence");
    for question in [
        "What are the user stories for refunds?",
        "What are the business requirements for refunds?",
    ] {
        let reply = report_turn(&alpha, ALPHA_CHAT, question, ChatIntent::Report, 0);
        assert!(reply.answer.contains("VIOLET731"), "A02 {question}");
        if question.contains("user stories") {
            assert!(reply.answer.contains("No matching imported user story"));
        }
    }
    for question in [
        "Check the requirements for login",
        "Do not run anything, explain login",
    ] {
        let reply = report_turn(&alpha, ALPHA_CHAT, question, ChatIntent::Report, 0);
        assert!(reply.reports.is_empty(), "A03 {question}");
    }
    let other = report_turn(&beta, BETA_CHAT, QUESTION, ChatIntent::Report, 0);
    assert!(
        other.answer.contains("AMBER921") && !other.answer.contains("VIOLET731"),
        "A07"
    );
    let saved = conversations::load(Some(&alpha), ALPHA_CHAT).unwrap();
    assert!(
        saved[0].reply.as_ref().unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("VIOLET731")
    );
    let again = report_turn(&alpha, ALPHA_CHAT, QUESTION, ChatIntent::Report, 0);
    assert!(
        again.answer.contains("VIOLET731") && !again.answer.contains("AMBER921"),
        "A07 reload"
    );
    import_report(&alpha,"stories.md",ReportKind::UserStories,
        "## US-ORDER-01 — Enter an order\nRule BR-ORDER-01\nAC-01A · Normal\nSubmit an order.\nLedger contains the order.\n\n## US-INVENTORY-01 — List stock\nAC-02A · Normal\nOpen inventory.\nStock appears.",false).unwrap();
    for query in [
        "have any test cases acoding to test the order",
        "can you list down the test cases",
        "show the user stories",
    ] {
        let answer = report_turn(&alpha, ALPHA_CHAT, query, ChatIntent::Report, 0).answer;
        assert!(
            answer.contains("US-ORDER-01") && answer.contains("stories.md"),
            "{answer}"
        );
        assert!(!answer.contains("US-INVENTORY-01"), "{answer}");
        if query.contains("test cases") {
            assert!(
                answer.contains("AC-01A") && answer.contains("Ledger contains the order."),
                "{answer}"
            );
        }
    }
    let all = report_turn(
        &alpha,
        ALPHA_CHAT,
        "list all user stories",
        ChatIntent::Report,
        0,
    );
    assert!(all.answer.contains("US-INVENTORY-01"));
    let general = conversations::begin(Some(&alpha), ALPHA_CHAT, "What is a singleton?").unwrap();
    assert_eq!(general.route, ChatIntent::Conversation);
    assert!(
        general
            .history
            .iter()
            .all(|turn| !turn.response.contains("VIOLET731"))
    );
    let progress = RunProgress::default();
    progress
        .bind_provider_conversation(general.provider_scope)
        .unwrap();
    assert!(
        conversations::answer_report_turn(&beta, BETA_CHAT, general.sequence, false, &progress)
            .is_err()
    );
    assert_eq!(
        chat_intent_with_context("Hi", true),
        ChatIntent::Greeting,
        "A08"
    );
    assert_eq!(
        chat_intent_with_context("Compare Git revisions from main to feature", false),
        ChatIntent::Git,
        "A08"
    );
}
