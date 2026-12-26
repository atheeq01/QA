use super::*;
use std::fs;

#[test]
fn harness_summaries_distinguish_failure_from_missing_results() {
    for (format, pass, fail) in [
        (
            "dotnet",
            "Passed! - Failed: 0, Passed: 1, Skipped: 0, Total: 1",
            "Failed! - Failed: 1, Passed: 0, Skipped: 0, Total: 1",
        ),
        (
            "pytest",
            "=== 1 passed in 0.01s ===",
            "=== 1 failed in 0.01s ===",
        ),
        (
            "go",
            "--- PASS: TestFixture (0.00s)",
            "--- FAIL: TestFixture (0.00s)",
        ),
        (
            "jest",
            "Tests: 1 passed, 1 total",
            "Tests: 1 failed, 1 total",
        ),
        ("vitest", "Tests 1 passed (1)", "Tests 1 failed (1)"),
    ] {
        assert_eq!(adapter::verdict(format, pass, "", 0).0, Verdict::Passed);
        assert_eq!(adapter::verdict(format, fail, "", 1).0, Verdict::Failed);
        assert_eq!(adapter::verdict(format, "", "", 0).0, Verdict::Blocked);
    }
}

#[test]
fn bounded_catalog_retains_runnable_cases() {
    let root = std::env::temp_dir().join(crate::browser::next_browser_run_id());
    fs::create_dir(&root).unwrap();
    let source = (0..301)
        .map(|n| format!("def test_{n}(): pass\n"))
        .collect::<String>();
    fs::write(root.join("test_many.py"), source).unwrap();
    let (tests, partial) = select(&root, "python tests").unwrap();
    assert_eq!(tests.len(), 300);
    assert!(partial);
    assert!(select(&root, "test case PY-1: stale").is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn route_catalog_execution() {
    for s in [
        "Inspect test case RUST-1: test_policy_read_only_classification test this",
        "Run test case JS-3: cart",
        "test mcp server",
        "check MCP tool fixture/echo",
        "run python tests",
        "run dotnet tests",
        "run ts tests",
    ] {
        assert!(requested(s));
        assert_eq!(
            crate::agent::chat_intent(s),
            crate::agent::ChatIntent::Execution
        );
    }
    for s in [
        "inspect test case JS-1: hello",
        "draft python tests",
        "draft a test for MCP tool fixture/echo",
        "check MCP tool fixture/echo extra",
        "test this working or not in this",
        "don't run tests",
    ] {
        assert!(!requested(s))
    }
}

#[test]
#[ignore = "requires standalone Windows sandbox and local runtimes"]
fn repository_sandbox_live() -> Result<(), String> {
    let dir = std::env::temp_dir().join(crate::browser::next_browser_run_id());
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    fs::create_dir(root.join("src")).unwrap();
    for (name, body) in [
        (
            "Cargo.toml",
            "[package]\nname='smoke'\nversion='0.1.0'\nedition='2021'\n",
        ),
        (
            "Cargo.lock",
            "version = 3\n[[package]]\nname = \"smoke\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "#[test]\nfn smoke() {assert_eq!(2+2,4);}"),
        (
            "SampleTests.csproj",
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net9.0</TargetFramework></PropertyGroup></Project>",
        ),
        ("SampleTests.cs", "[Fact]\npublic void NoHarness() {}"),
        (
            "test_sample.py",
            "import unittest\nclass Example(unittest.TestCase):\n    def test_sample(self): self.assertTrue(True)\n",
        ),
        (
            "good.test.js",
            "const test=require('node:test');\ntest('good',()=>{});",
        ),
        (
            "bad.test.js",
            "const test=require('node:test');\ntest('bad',()=>{throw Error('bad')});",
        ),
        (
            "good.test.ts",
            "import test from 'node:test';\ntest('typed',()=>{const n:number=1});",
        ),
        (
            "server.py",
            r#"import sys,json
for line in sys.stdin:
    m=json.loads(line)
    method=m['method']
    if method=='notifications/initialized':
        continue
    if method=='initialize':
        result={'serverInfo':{'name':'fixture','version':'1'},'capabilities':{'tools':{}},'protocolVersion':m['params']['protocolVersion']}
    elif method=='tools/list':
        result={'tools':[{'name':'echo','inputSchema':{'type':'object'}}]} if m['params'].get('cursor')=='page2' else {'tools':[], 'nextCursor':'page2'}
    else:
        sys.exit(3)
    print(json.dumps({'jsonrpc':'2.0','result':result,'id':m['id']}),flush=True)"#,
        ),
        (
            ".qa-forge.json",
            r#"{"schema_version":1,"workspace_id":"","app_type":"api","start":{"command":"python","args":["server.py"]},"mcp_servers":[{"name":"fixture","command":"python","args":["server.py"]}]}"#,
        ),
    ] {
        fs::write(root.join(name), body).unwrap();
    }
    let ws = crate::workspace::register(&root)?;
    let mut failures = Vec::new();
    for (goal, expected) in [
        ("run rust tests", "passed"),
        ("run dotnet tests", "blocked"),
        ("run python tests", "passed"),
        ("run ts tests", "passed"),
        ("run js tests", "failed"),
        ("test mcp server", "passed"),
        ("check MCP tool fixture/echo", "passed"),
        ("check MCP tool fixture/absent", "failed"),
    ] {
        let request = serde_json::from_value(json!({"workspace_id":ws.id,"prompt":goal})).unwrap();
        let workflow = crate::qa_workflow::run(request, &RunProgress::default())?;
        let output = serde_json::to_value(workflow).unwrap();
        let result = output["steps"].as_array().unwrap().last().unwrap();
        eprintln!("{goal} {} {}", output["directory"], result["summary"]);
        if result["status"] != expected
            || output["verdict"].as_str().unwrap_or("").to_lowercase() != expected
        {
            failures.push(goal)
        }
    }
    fs::remove_dir_all(root).unwrap();
    assert!(failures.is_empty(), "{failures:?}");
    Ok(())
}

#[test]
#[ignore = "requires the configured ERP synthetic repository and Windows sandbox"]
fn erp_guardrail_chat() -> Result<(), String> {
    let path = crate::ai::repo_dotenv_value("QA_ERP_TEST_PROJECT").ok_or("Missing ERP fixture")?;
    let ws = crate::workspace::register(Path::new(&path))?;
    let request=serde_json::from_value(json!({"workspace_id":ws.id,"prompt":"Inspect test case RUST-1: test_policy_read_only_classification test this"})).unwrap();
    let output =
        serde_json::to_value(crate::qa_workflow::run(request, &RunProgress::default())?).unwrap();
    eprintln!(
        "{} {}",
        output["directory"],
        output["steps"].as_array().unwrap().last().unwrap()["summary"]
    );
    assert_eq!(output["verdict"], "Passed");
    Ok(())
}

#[test]
fn source_inventory_is_separate_from_live_verification() {
    assert_eq!(target("crawl MCP tools."), Some("mcp inventory"));
    assert!(mcp_request("list MCP tools"));
    assert_ne!(target("check MCP tools"), Some("mcp inventory"));
    let names = vec!["echo".to_owned(), "echo".to_owned()];
    assert_eq!(mcp_inventory(&[], false)["status"], "inconclusive");
    assert!(
        mcp_inventory(&names, false)["detail"]
            .as_str()
            .unwrap()
            .contains("1 distinct")
    );
    assert_eq!(
        crate::dynamic_runner::aggregate_runtime_status(&[mcp_inventory(&names, true)]),
        "inconclusive"
    );
}
