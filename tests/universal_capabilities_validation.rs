use rusqlite::Connection;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use ui_automation::capabilities::load_or_discover_capabilities;
use ui_automation::workspace::profile::{
    AppKind, DatabaseProfile, LogsProfile, McpServerProfile, NamedSelector, ProjectRuntimeProfile,
    RUNTIME_PROFILE_SCHEMA_VERSION,
};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("qa_forge_universal_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[cfg(windows)]
#[test]
#[ignore = "requires a built Windows worker, configured trusted Tk interpreter, and interactive desktop"]
fn approved_tk_fixture_runs_and_unenrolled_tk_source_stays_blocked() {
    use ui_automation::{
        mcp_tools::{McpGroup, McpScope, call_tool},
        runtime, workspace,
    };
    let data = temp_dir("tk-native");
    runtime::set_host_data_root(&data.join("qa-data")).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/python-tk");
    let unenrolled = data.join("unrelated");
    fs::create_dir(&unenrolled).unwrap();
    fs::copy(fixture.join("quote.py"), unenrolled.join("quote.py")).unwrap();

    for (workspace_root, verdict) in [(unenrolled, "blocked"), (fixture, "passed")] {
        let registered =
            serde_json::to_value(workspace::register(&workspace_root).unwrap()).unwrap();
        let id = registered["id"].as_str().unwrap();
        let profile = workspace::profile::load_or_discover(id).unwrap();
        assert_eq!(profile.app_type, AppKind::PythonDesktop);
        let result = call_tool(
            McpGroup::Full,
            McpScope::Qa,
            "project_run_universal_qa",
            &json!({"workspace_id": id, "confirmed": true, "goal": "verify Tk quote"}),
        )
        .unwrap();
        assert_eq!(result["aggregate_status"], verdict, "{result}");
        if verdict == "passed" {
            assert_eq!(result["steps"][0]["assertion"]["observed"], 42);
        }
    }
}

#[test]
fn discovers_and_caches_python_openapi_and_sqlite_capabilities() {
    let root = temp_dir("python");
    fs::write(
        root.join("pyproject.toml"),
        "[project]\nname = \"py-app\"\n",
    )
    .unwrap();
    fs::write(
        root.join("openapi.json"),
        json!({
            "openapi": "3.0.0",
            "paths": {
                "/health": { "get": {} },
                "/items": { "get": {}, "post": {} }
            }
        })
        .to_string(),
    )
    .unwrap();
    let db_path = root.join("app.db");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute(
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        [],
    )
    .unwrap();
    drop(conn);

    let profile = ProjectRuntimeProfile {
        schema_version: RUNTIME_PROFILE_SCHEMA_VERSION,
        workspace_id: "test-py-ws".into(),
        app_type: AppKind::Api,
        profile_id: Some("py-service".into()),
        mcp_server: None,
        mcp_servers: vec![],
        ui_selectors: vec![],
        routes: vec!["/health".into(), "/items".into()],
        regression_scenarios: vec![],
        base_url: None,
        ready_url: None,
        ready_text: None,
        build: None,
        start: None,
        auth: None,
        database: Some(DatabaseProfile {
            kind: "sqlite".into(),
            target: "app.db".into(),
            read_only_checks: vec![],
        }),
        logs: LogsProfile::default(),
        api_checks: vec![],
        discovered_from: vec![],
    };
    profile.validate(&root).expect("python profile valid");

    let (caps1, cached1) =
        load_or_discover_capabilities("test-py-ws", &root, Some(&profile)).expect("discover");
    assert!(!cached1, "first run should not hit cache");
    assert!(caps1.test_runners.contains(&"python_unittest".to_owned()));
    assert!(
        caps1
            .api_endpoints
            .iter()
            .any(|e| e.method == "POST" && e.path == "/items")
    );
    assert!(
        caps1
            .database_schemas
            .iter()
            .any(|t| t.table == "items" && t.columns.contains(&"name".to_owned()))
    );

    let (caps2, cached2) =
        load_or_discover_capabilities("test-py-ws", &root, Some(&profile)).expect("cache hit");
    assert!(cached2, "repeat run with same fingerprint must hit cache");
    assert_eq!(caps1.workspace_fingerprint, caps2.workspace_fingerprint);

    let conn = Connection::open(&db_path).unwrap();
    conn.execute("ALTER TABLE items ADD COLUMN price INTEGER", [])
        .unwrap();
    drop(conn);
    let (updated_schema, cached) =
        load_or_discover_capabilities("test-py-ws", &root, Some(&profile)).unwrap();
    assert!(
        cached,
        "schema refresh should preserve the static cache hit"
    );
    assert!(updated_schema.database_schemas.iter().any(|table| {
        table.table == "items" && table.columns.iter().any(|column| column == "price")
    }));

    let spec = root.join("openapi.json");
    let original = fs::read_to_string(&spec).unwrap();
    let edited = original.replace("/items", "/stock");
    assert_eq!(original.len(), edited.len());
    fs::write(&spec, edited).unwrap();
    let (updated_api, cached) =
        load_or_discover_capabilities("test-py-ws", &root, Some(&profile)).unwrap();
    assert!(!cached, "same-size OpenAPI edit must invalidate the cache");
    assert!(updated_api.api_endpoints.iter().any(|e| e.path == "/stock"));
    assert!(!updated_api.api_endpoints.iter().any(|e| e.path == "/items"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn discovers_dotnet_js_ts_and_rust_runners_without_core_changes() {
    let dotnet_dir = temp_dir("dotnet");
    fs::write(
        dotnet_dir.join("App.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\"></Project>",
    )
    .unwrap();
    let (dn_caps, _) =
        load_or_discover_capabilities("test-dotnet-ws", &dotnet_dir, None).expect("dotnet");
    assert!(dn_caps.test_runners.contains(&"dotnet_test".to_owned()));
    fs::rename(dotnet_dir.join("App.csproj"), dotnet_dir.join("New.csproj")).unwrap();
    let (renamed, cached) =
        load_or_discover_capabilities("test-dotnet-ws", &dotnet_dir, None).unwrap();
    assert!(!cached, "renaming a project must invalidate the cache");
    assert_eq!(renamed.source_surfaces[0].path, "New.csproj");
    let _ = fs::remove_dir_all(&dotnet_dir);

    let ts_dir = temp_dir("ts");
    fs::write(ts_dir.join("package.json"), "{\"name\":\"ts-app\"}").unwrap();
    fs::write(ts_dir.join("tsconfig.json"), "{}").unwrap();
    let (ts_caps, _) = load_or_discover_capabilities("test-ts-ws", &ts_dir, None).expect("ts");
    assert!(ts_caps.test_runners.contains(&"node_test".to_owned()));
    assert!(
        ts_caps
            .source_surfaces
            .iter()
            .any(|s| s.kind == "typescript_config")
    );
    let _ = fs::remove_dir_all(&ts_dir);

    let rust_dir = temp_dir("rust");
    fs::write(
        rust_dir.join("Cargo.toml"),
        "[package]\nname=\"r\"\nversion=\"0.1.0\"\n",
    )
    .unwrap();
    let (rs_caps, _) =
        load_or_discover_capabilities("test-rust-ws", &rust_dir, None).expect("rust");
    assert!(rs_caps.test_runners.contains(&"cargo_test".to_owned()));
    let _ = fs::remove_dir_all(&rust_dir);
}

#[test]
fn optional_erp_regression_profile_validates_declaratively() {
    let root = temp_dir("erp-profile");
    let profile = ProjectRuntimeProfile {
        schema_version: RUNTIME_PROFILE_SCHEMA_VERSION,
        workspace_id: "erp-regression".into(),
        app_type: AppKind::Tauri,
        profile_id: Some("spil-mini-erp-regression".into()),
        mcp_server: None,
        mcp_servers: vec![McpServerProfile {
            name: "erp-backend".into(),
            command: "dotnet".into(),
            args: vec!["run".into()],
            cwd: String::new(),
            env_allowlist: vec!["ASPNETCORE_ENVIRONMENT".into()],
        }],
        ui_selectors: vec![NamedSelector {
            name: "chat_input".into(),
            selector: "textarea[placeholder^='Enter command']".into(),
        }],
        routes: vec!["/setup".into(), "/orders".into()],
        regression_scenarios: vec!["dashboard_smoke".into(), "chat_order".into()],
        base_url: None,
        ready_url: None,
        ready_text: None,
        build: None,
        start: None,
        auth: None,
        database: None,
        logs: LogsProfile::default(),
        api_checks: vec![],
        discovered_from: vec!["optional-profile".into()],
    };
    profile
        .validate(&root)
        .expect("optional ERP regression profile validates");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn discovers_live_stdio_mcp_tools_and_schemas_without_erp_tool() {
    let bin = env!("CARGO_BIN_EXE_ui_automation");
    let cwd = std::env::current_dir().expect("cwd");
    let tools =
        ui_automation::mcp::discover_stdio_tools(bin, &["mcp", "full", "--scope", "qa"], &cwd)
            .expect("discover live stdio mcp tools");
    assert!(
        !tools.is_empty(),
        "live stdio MCP server should advertise discovered tools"
    );
    assert!(
        tools.iter().any(|t| t.name == "project_run_universal_qa"),
        "universal QA tool must be discovered via tools/list"
    );
    assert!(
        !tools.iter().any(|t| t.name == "project_replay_erp"),
        "hard-coded project_replay_erp must not be advertised"
    );
}
