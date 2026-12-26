use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use ui_automation::{
    agent::ChatIntent,
    mcp_tools::{McpGroup, McpScope, call_tool},
    qa_catalog::conversations,
    run_progress::RunProgress,
    runtime,
    workspace::{
        self,
        report_knowledge::{ReportKind, import_report},
    },
};

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "r2-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        runtime::set_host_data_root(&root.join("data")).unwrap();
        root
    })
}
fn register(name: &str) -> String {
    let dir = root().join(name);
    fs::create_dir(&dir).unwrap();
    serde_json::to_value(workspace::register(&dir).unwrap()).unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}

#[test]
fn b01_report_ignores_conflicting_snapshot() {
    let started = Instant::now();
    let alpha = register("alpha");
    let beta = register("beta");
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
    let other = import(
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

    // Seed the FTS reader directly so no Git refs or index are required.
    let dir = root().join("data/repo-library");
    fs::create_dir_all(&dir).unwrap();
    let db = rusqlite::Connection::open(dir.join("conflict.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE snapshot_meta(key,value);
      CREATE TABLE library_entries(id INTEGER PRIMARY KEY,kind,path,title,body,line_hint);
      CREATE VIRTUAL TABLE library_fts USING fts5(kind,path,title,body);
      INSERT INTO library_entries VALUES(1,'doc','policy.md','Returns','Asterplum day 99. LIBRARY99',2);
      INSERT INTO library_fts SELECT kind,path,title,body FROM library_entries;").unwrap();
    let meta = json!({"snapshot_id":"conflict","repo_id":"fixture","branch":"demo","commit_oid":"a".repeat(40),"created_at_epoch_ms":1,"files_indexed":1,"docs_count":1,"symbols_count":0,"features_count":0,"commits_count":0,"db_path":""});
    db.execute(
        "INSERT INTO snapshot_meta VALUES ('meta_json',?1)",
        [meta.to_string()],
    )
    .unwrap();
    drop(db);
    assert_eq!(
        ui_automation::repo_library::list_snapshots().unwrap().len(),
        1
    );
    let search =
        |args| call_tool(McpGroup::Knowledge, McpScope::Qa, "search_knowledge", &args).unwrap();
    let explicit = search(json!({"query":"Asterplum","snapshot_id":"conflict"}));
    assert_eq!(explicit["snapshot_id"], "conflict");
    assert!(
        explicit["citations"][0]["snippet"]
            .as_str()
            .unwrap()
            .contains("LIBRARY99")
    );
    let generic = search(json!({"query":"Asterplum"}));
    assert!(generic.get("snapshot_id").is_none() && !generic.to_string().contains("LIBRARY99"));
    for (id, chat, doc, marker) in [
        (
            &alpha,
            "11111111-1111-4111-8111-111111111111",
            current,
            "VIOLET731",
        ),
        (
            &beta,
            "22222222-2222-4222-8222-222222222222",
            other,
            "AMBER921",
        ),
    ] {
        let turn = conversations::begin(Some(id), chat, "/reports Asterplum").unwrap();
        assert_eq!(turn.route, ChatIntent::Report);
        let progress = RunProgress::default();
        progress
            .bind_provider_conversation(turn.provider_scope)
            .unwrap();
        let reply =
            conversations::answer_report_turn(id, chat, turn.sequence, false, &progress).unwrap();
        assert_eq!(progress.snapshot().model_requests, 0);
        assert_eq!(reply.reports.len(), 1);
        let hit = &reply.reports[0];
        assert_eq!(hit.sha256, doc.sha256);
        assert_eq!((hit.start_line, hit.end_line), (2, 2));
        assert!(hit.text.contains(marker) && !hit.text.contains("LIBRARY99"));
        eprintln!(
            "B01 Report sha256={} line=2 marker={marker} snapshot=conflict implicit=false model=0 ms={}",
            hit.sha256,
            started.elapsed().as_millis()
        );
    }
}

// The child runs the real stdio loop with an empty runtime profile and a
// private host data store. It never starts an app, ERP backend or browser.
#[test]
fn b02_stdio_survives_optional_fields() {
    if std::env::var_os("R2_STDIO_CHILD").is_some() {
        // Register the same empty folder in an independent, newly created store.
        // Never take a writable cache location from the environment or parent.
        let sentinel = root().join("data/project-graphs/another-project/check.txt");
        fs::create_dir_all(sentinel.parent().unwrap()).unwrap();
        fs::write(&sentinel, "synthetic").unwrap();
        workspace::register(&std::env::current_dir().unwrap().join("empty")).unwrap();
        ui_automation::mcp::serve_custom_stdio(McpGroup::Full, McpScope::Qa).unwrap();
        eprintln!("sentinel_preserved={}", sentinel.exists());
        return;
    }
    let id = register("empty");
    let required = json!({"workspace_id":id,"goal":"synthetic","confirmed":true});
    let mut failures = Vec::new();
    let mut check = |name: &str, case: &str, args: Value| {
        let started = Instant::now();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "b02_stdio_survives_optional_fields",
                "--nocapture",
                "--quiet",
            ])
            .current_dir(root())
            .env("R2_STDIO_CHILD", "1")
            .env("QA_ERP_TEST_PROJECT", "")
            .env("QA_STUDIO_LOGS", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        for message in [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":args}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
        ] {
            writeln!(input, "{message}").unwrap();
        }
        drop(input);
        let output = child.wait_with_output().unwrap();
        let responses: Vec<Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        let reply = responses.iter().find(|r| r["id"] == 2);
        let survived = responses
            .iter()
            .any(|r| r["id"] == 3 && r["result"]["tools"].is_array());
        let structured =
            reply.is_some_and(|r| r["result"].is_object() || r["error"]["code"].is_number());
        let rejected =
            reply.is_some_and(|r| r["result"]["isError"] == true || r["error"]["code"].is_number());
        let stderr = String::from_utf8_lossy(&output.stderr);
        let panic = stderr.contains("panicked");
        let deleted = stderr.contains("sentinel_preserved=false");
        let location = stderr
            .lines()
            .find(|line| line.contains("handlers.rs"))
            .and_then(|line| line.split("handlers.rs:").nth(1))
            .unwrap_or("-");
        eprintln!(
            "B02 {name} {case} exit={:?} structured={structured} rejected={rejected} survivor={survived} panic={panic} handler={location} deleted={deleted} ms={}",
            output.status.code(),
            started.elapsed().as_millis()
        );
        if !output.status.success()
            || !structured
            || !survived
            || panic
            || deleted
            || (name == "project_clear_cache" && !rejected)
        {
            failures.push(format!("{name}/{case}"));
        }
    };
    for (name, optional) in [
        (
            "project_run_universal_qa",
            json!({"web":null,"qa_brief":"","history_context":""}),
        ),
        (
            "project_replay_erp",
            json!({"inventory_grounded":false,"intent":"auto","run_ui":false,"run_backend_mcp":false,"scan_backend_logs":false,"qa_brief":"","history_context":""}),
        ),
    ] {
        check(name, "required", required.clone());
        for key in optional.as_object().unwrap().keys() {
            let mut args = required.clone();
            args.as_object_mut()
                .unwrap()
                .extend(optional.as_object().unwrap().clone());
            args.as_object_mut().unwrap().remove(key);
            check(name, key, args);
        }
    }
    // Fake cache storage contains no user files. Missing scope must fail closed.
    check("project_clear_cache", "absent", json!({}));
    check("project_clear_cache", "blank", json!({"workspace_id":" "}));
    assert!(failures.is_empty(), "failed cases {failures:?}");
}

#[test]
fn b04_dispatcher_rejects_invalid_before_execution() {
    for (name, args) in [
        ("project_run_universal_qa", json!({"confirmed":true})),
        (
            "project_run_universal_qa",
            json!({"workspace_id":"fixture","goal":"x","confirmed":"true"}),
        ),
        ("project_clear_cache", json!({"workspace_id":42})),
        ("unknown_r2", json!({})),
    ] {
        let invoke = || call_tool(McpGroup::Full, McpScope::Qa, name, &args).unwrap_err();
        let error = invoke();
        assert!(error.0 && !error.1.is_empty());
        assert_eq!(error, invoke());
    }
}

#[test]
fn b01_missing_index_is_read_only_and_distinct_from_empty_search() {
    let id = register("no-index");
    let lookup = |chat| {
        let turn = conversations::begin(Some(&id), chat, "/reports Unrelatedterm").unwrap();
        let progress = RunProgress::default();
        progress
            .bind_provider_conversation(turn.provider_scope)
            .unwrap();
        let reply =
            conversations::answer_report_turn(&id, chat, turn.sequence, false, &progress).unwrap();
        assert_eq!(progress.snapshot().model_requests, 0);
        assert!(reply.reports.is_empty());
        reply.answer
    };
    assert!(lookup("33333333-3333-4333-8333-333333333333").contains("no report index"));
    assert!(
        !root()
            .join(format!("data/report-knowledge/{id}.sqlite3"))
            .exists()
    );
    import_report(
        &id,
        "warehouse.md",
        ReportKind::Other,
        "Warehouse count is 150.",
        false,
    )
    .unwrap();
    assert!(lookup("44444444-4444-4444-8444-444444444444").contains("No report passages matched"));
}
