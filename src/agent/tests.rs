use super::budget::AgentBudget;
use super::provider::{MultiProviderClient, ProviderConfig, ProviderKind, TokenUsage};
use super::{AgentSession, AutoApproveReadOnly, AutoDenyAll};
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::Duration;

fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut expected_total: Option<usize> = None;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if expected_total.is_none()
                    && let Some(sep) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&raw[..sep]);
                    let cl = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    expected_total = Some(sep + 4 + cl);
                }
                if let Some(total) = expected_total
                    && raw.len() >= total
                {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&raw).into_owned()
}

fn spawn_mock_http_server(responses: Vec<String>) -> (String, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local_addr");
    let base_url = format!("http://{addr}");
    let handle = thread::spawn(move || {
        let mut captured = Vec::new();
        for body in responses {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            captured.push(read_http_request(&mut stream));
            let http = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(http.as_bytes()).expect("write response");
            let _ = stream.flush();
        }
        captured
    });
    (base_url, handle)
}

#[test]
fn classified_tool_results_require_cloud_opt_in_but_remain_available_locally() {
    struct ApproveFixture;
    impl super::ApprovalHandler for ApproveFixture {
        fn approve(
            &mut self,
            _tool: &super::provider::ToolDefinition,
            _call: &super::provider::ToolCall,
        ) -> bool {
            true
        }
    }

    for (provider, permission, expected) in [
        (ProviderKind::OpenAi, None, false),
        (
            ProviderKind::OpenAi,
            Some(crate::workspace::privacy::DATABASE_EVIDENCE_DATA_CLASS),
            true,
        ),
        (ProviderKind::LocalModel, None, true),
    ] {
        let (base, server) = spawn_mock_http_server(vec![
            json!({"choices": [{"message": {"role": "assistant", "content": "",
                "tool_calls": [{"id": "oracle_call", "type": "function",
                    "function": {"name": "business_oracle", "arguments": "{}"}}]}}]})
            .to_string(),
            json!({"choices": [{"message": {"role": "assistant", "content": "done"}}]}).to_string(),
        ]);
        let mut config = ProviderConfig::with_test_endpoint(
            provider,
            "synthetic",
            base,
            !provider.is_local(),
            (!provider.is_local()).then(|| "synthetic-key".to_owned()),
        );
        config
            .allowed_data_classes
            .extend(permission.map(str::to_owned));
        let mut session = AgentSession::new(MultiProviderClient::new(config), provider.is_local());
        let run = session
            .run_turn_with_executor("Check the fixture", &mut ApproveFixture, |name, _| {
                assert_eq!(name, "business_oracle");
                Ok(json!({"sqlite_value": "FIXTURE_SQL_VALUE"}).to_string())
            })
            .expect("two mocked turns");
        assert!(run.tool_trace[0].ok);
        let requests = server.join().expect("join loopback server");
        assert_eq!(requests[1].contains("FIXTURE_SQL_VALUE"), expected);
    }
}

#[test]
fn all_four_providers_complete_and_roundtrip_tools_against_loopback_mocks() {
    // 1. Gemini: tool call then final answer
    let (base, srv) = spawn_mock_http_server(vec![
        json!({
            "candidates": [{
                "content": { "parts": [{ "functionCall": { "id": "native-call-1", "name": "pilot_report", "args": {} }, "thoughtSignature": "opaque-mock-signature" }] },
                "finishReason": "STOP"
            }],
            "usageMetadata": { "promptTokenCount": 12, "candidatesTokenCount": 6, "thoughtsTokenCount": 3 }
        })
        .to_string(),
        json!({
            "candidates": [{
                "content": { "parts": [{ "text": "Gemini done" }] },
                "finishReason": "STOP"
            }],
            "usageMetadata": { "promptTokenCount": 20, "candidatesTokenCount": 5 }
        })
        .to_string(),
    ]);
    let cfg = ProviderConfig::with_test_endpoint(
        ProviderKind::Gemini,
        crate::ai::DEFAULT_GEMINI_MODEL,
        base,
        true,
        Some("GEM_TEST_KEY".into()),
    );
    let mut sess = AgentSession::new(MultiProviderClient::new(cfg), false);
    let mut approver = AutoApproveReadOnly;
    let res = sess
        .run_turn_with_executor("check pilot", &mut approver, |name, _| {
            assert_eq!(name, "pilot_report");
            Ok("{\"status\":\"ok\"}".into())
        })
        .expect("gemini turn");
    assert_eq!(res.reply, "Gemini done");
    assert_eq!(res.steps_taken, 2);
    assert_eq!(res.budget.output_tokens, 14);
    assert_eq!(res.tool_trace.len(), 1);
    assert!(res.tool_trace[0].ok);
    let reqs = srv.join().expect("join gemini");
    assert!(reqs[0].contains("x-goog-api-key: GEM_TEST_KEY"));
    assert!(reqs[1].contains("\"thoughtSignature\":\"opaque-mock-signature\""));
    assert!(reqs[1].contains("\"functionResponse\":{\"id\":\"native-call-1\""));

    // 2. OpenAI
    let (base, srv) = spawn_mock_http_server(vec![
        json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "pilot_report", "arguments": "{}" }
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 4 }
        })
        .to_string(),
        json!({
            "choices": [{
                "message": { "role": "assistant", "content": "OpenAI done" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 15, "completion_tokens": 3 }
        })
        .to_string(),
    ]);
    let cfg = ProviderConfig::with_test_endpoint(
        ProviderKind::OpenAi,
        "gpt-4o-mini",
        base,
        true,
        Some("OAI_TEST_KEY".into()),
    );
    let mut sess = AgentSession::new(MultiProviderClient::new(cfg), false);
    let res = sess
        .run_turn_with_executor("check", &mut approver, |_, _| Ok("ok".into()))
        .expect("openai turn");
    assert_eq!(res.reply, "OpenAI done");
    let reqs = srv.join().expect("join openai");
    assert!(reqs[0].contains("Authorization: Bearer OAI_TEST_KEY"));

    // 3. Anthropic
    let (base, srv) = spawn_mock_http_server(vec![
        json!({
            "content": [{
                "type": "tool_use",
                "id": "toolu_1",
                "name": "pilot_report",
                "input": {}
            }],
            "stop_reason": "tool_use",
            "usage": { "input_tokens": 11, "output_tokens": 5 }
        })
        .to_string(),
        json!({
            "content": [{ "type": "text", "text": "Anthropic done" }],
            "stop_reason": "end_turn",
            "usage": { "input_tokens": 16, "output_tokens": 4 }
        })
        .to_string(),
    ]);
    let cfg = ProviderConfig::with_test_endpoint(
        ProviderKind::Anthropic,
        "claude-3-5-sonnet-latest",
        base,
        true,
        Some("ANT_TEST_KEY".into()),
    );
    let mut sess = AgentSession::new(MultiProviderClient::new(cfg), false);
    let res = sess
        .run_turn_with_executor("check", &mut approver, |_, _| Ok("ok".into()))
        .expect("anthropic turn");
    assert_eq!(res.reply, "Anthropic done");
    let reqs = srv.join().expect("join anthropic");
    assert!(reqs[0].contains("x-api-key: ANT_TEST_KEY"));
    assert!(reqs[0].contains("anthropic-version: 2023-06-01"));

    // 4. Ollama (local, allow_cloud = false, no API key)
    let (base, srv) = spawn_mock_http_server(vec![
        json!({
            "message": { "role": "assistant", "content": "Ollama local done" },
            "done_reason": "stop",
            "prompt_eval_count": 8,
            "eval_count": 4
        })
        .to_string(),
    ]);
    let cfg =
        ProviderConfig::with_test_endpoint(ProviderKind::Ollama, "llama3.2", base, false, None);
    let mut sess = AgentSession::new(MultiProviderClient::new(cfg), true);
    let res = sess
        .run_turn_with_executor("hi", &mut approver, |_, _| Ok("unused".into()))
        .expect("ollama turn");
    assert_eq!(res.reply, "Ollama local done");
    assert_eq!(res.budget.estimated_usd, 0.0);
    let _ = srv.join().expect("join ollama");
}

#[test]
fn cloud_agent_rejects_raw_project_tool_sessions() {
    let mut cloud = ProviderConfig::with_test_endpoint(
        ProviderKind::OpenAi,
        "mock",
        "https://api.openai.com/v1",
        true,
        Some("synthetic-test-key".into()),
    );
    cloud.allowed_data_classes.push("project".into());
    let mut session =
        AgentSession::new(MultiProviderClient::new(cloud), false).with_data_class("project");
    let error = session
        .run_turn_with_executor("Trace the entry point", &mut AutoApproveReadOnly, |_, _| {
            panic!("project tools should not execute with a cloud provider")
        })
        .unwrap_err();
    assert!(error.contains("Raw project tools are unavailable to cloud providers"));
}

#[test]
fn cloud_providers_deny_egress_by_default_and_redact_debug() {
    let cfg = ProviderConfig::with_test_endpoint(
        ProviderKind::OpenAi,
        "gpt-4o-mini",
        "https://api.openai.com/v1",
        false,
        Some("SECRET_OAI_KEY".into()),
    );
    let dbg = format!("{cfg:?}");
    assert!(dbg.contains("[REDACTED]"));
    assert!(!dbg.contains("SECRET_OAI_KEY"));

    let mut sess = AgentSession::new(MultiProviderClient::new(cfg), false);
    let mut approver = AutoDenyAll;
    let err = sess
        .run_turn("hello", &mut approver)
        .expect_err("cloud egress must be denied");
    assert!(err.contains("cloud egress denied"), "got: {err}");
}

#[test]
fn approval_policy_denies_mutating_tools_when_not_approved() {
    let (base, srv) = spawn_mock_http_server(vec![
        json!({
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": [{ "function": { "name": "run_scenario", "arguments": {} } }]
            }
        })
        .to_string(),
        json!({
            "message": { "role": "assistant", "content": "Stopped after denial" }
        })
        .to_string(),
    ]);
    let cfg =
        ProviderConfig::with_test_endpoint(ProviderKind::Ollama, "llama3.2", base, false, None);
    let mut sess = AgentSession::new(MultiProviderClient::new(cfg), true);
    let mut approver = AutoApproveReadOnly;
    let mut executed = false;
    let res = sess
        .run_turn_with_executor("run scenario", &mut approver, |_, _| {
            executed = true;
            Ok("should not run".into())
        })
        .expect("turn completes after denial");
    assert!(!executed);
    assert_eq!(res.tool_trace.len(), 1);
    assert!(!res.tool_trace[0].approved);
    assert!(res.tool_trace[0].summary.contains("denied"));
    let _ = srv.join();
}

#[test]
fn budget_exhaustion_fails_closed() {
    let mut b = AgentBudget {
        max_calls: 1,
        ..AgentBudget::default()
    };
    assert!(b.check_before_call(false).is_ok());
    b.record_call(
        TokenUsage {
            reported: true,
            input_tokens: 10,
            output_tokens: 5,
            reasoning_tokens: 0,
        },
        false,
    );
    let err = b
        .check_before_call(false)
        .expect_err("second call must fail");
    assert!(err.contains("call budget exhausted"));
}

#[test]
fn over_budget_response_cannot_execute_a_tool() {
    let (base, srv) = spawn_mock_http_server(vec![
        json!({
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": [{ "function": { "name": "pilot_report", "arguments": {} } }]
            },
            "eval_count": 5
        })
        .to_string(),
    ]);
    let cfg = ProviderConfig::with_test_endpoint(ProviderKind::Ollama, "local", base, false, None);
    let mut session =
        AgentSession::new(MultiProviderClient::new(cfg), true).with_budget(AgentBudget {
            max_output_tokens: 4,
            ..AgentBudget::default()
        });
    let error = session
        .run_turn_with_executor("report", &mut AutoApproveReadOnly, |_, _| {
            panic!("tool executed after the provider exceeded the budget")
        })
        .expect_err("the response exceeds the output budget");
    assert!(error.contains("exceeded"));
    srv.join().unwrap();
}

#[test]
fn empty_provider_reply_fails_the_turn() {
    let (base, srv) = spawn_mock_http_server(vec![
        json!({ "message": { "role": "assistant", "content": "" }, "eval_count": 48 }).to_string(),
    ]);
    let cfg = ProviderConfig::with_test_endpoint(ProviderKind::Ollama, "local", base, false, None);
    let mut session =
        AgentSession::new(MultiProviderClient::new(cfg), true).with_headless_tools(false);
    let error = session
        .run_turn("reply", &mut super::AutoDenyAll)
        .expect_err("empty content cannot count as a successful turn");
    assert!(error.contains("no answer"));
    srv.join().unwrap();
}

#[test]
fn tool_registry_probe_project_executes_against_web_fixture() {
    let (base, srv) = spawn_mock_http_server(vec![
        json!({
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": [{
                    "function": {
                        "name": "probe_project",
                        "arguments": { "project_dir": "fixtures/web" }
                    }
                }]
            }
        })
        .to_string(),
        json!({
            "message": { "role": "assistant", "content": "Probed web fixture" }
        })
        .to_string(),
    ]);
    let cfg =
        ProviderConfig::with_test_endpoint(ProviderKind::Ollama, "llama3.2", base, false, None);
    let mut sess = AgentSession::new(MultiProviderClient::new(cfg), true);
    let mut approver = AutoApproveReadOnly;
    let res = sess
        .run_turn("probe fixtures/web", &mut approver)
        .expect("probe turn");
    assert_eq!(res.reply, "Probed web fixture");
    assert_eq!(res.tool_trace.len(), 1);
    assert!(res.tool_trace[0].ok);
    let _ = srv.join();
}

struct SpyApprover {
    calls: usize,
    allow: bool,
}

impl super::ApprovalHandler for SpyApprover {
    fn approve(
        &mut self,
        _tool: &super::provider::ToolDefinition,
        _call: &super::provider::ToolCall,
    ) -> bool {
        self.calls += 1;
        self.allow
    }
}

#[test]
fn malformed_args_rejected_before_approval_or_execution() {
    let invalid_cases = vec![
        ("pilot_report", json!({ "extra": 1 })),
        ("probe_project", json!({})),
        ("probe_project", json!({ "project_dir": 123 })),
        ("probe_project", json!({ "project_dir": "" })),
        (
            "probe_project",
            json!({ "project_dir": "fixtures/web", "unknown": true }),
        ),
        ("browser_inspect", json!({ "timeout_ms": "1000" })),
        ("browser_inspect", json!({ "timeout_ms": 100 })),
        ("browser_inspect", json!({ "timeout_ms": 999_999 })),
        ("explore_web", json!({ "max_states": 0 })),
        ("explore_web", json!({ "max_actions": 101 })),
        ("windows_smoke", json!({})),
        ("windows_smoke", json!({ "target": "macos" })),
        ("run_scenario", json!({ "broken_mode": "invalid_mode" })),
        ("tauri_run", json!({ "timeout_ms": 60_001 })),
        ("incidents_read", json!({ "run_id": "../escape" })),
        ("pilot_report", json!(["not-an-object"])),
    ];

    for (tool_name, args) in invalid_cases {
        let (base, srv) = spawn_mock_http_server(vec![
            json!({
                "message": {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{ "function": { "name": tool_name, "arguments": args } }]
                }
            })
            .to_string(),
            json!({
                "message": { "role": "assistant", "content": "Handled invalid args" }
            })
            .to_string(),
        ]);
        let cfg =
            ProviderConfig::with_test_endpoint(ProviderKind::Ollama, "llama3.2", base, false, None);
        let mut sess = AgentSession::new(MultiProviderClient::new(cfg), true);
        let mut approver = SpyApprover {
            calls: 0,
            allow: true,
        };
        let mut executed = false;
        let res = sess
            .run_turn_with_executor("test malformed", &mut approver, |_, _| {
                executed = true;
                Ok("must not execute".into())
            })
            .expect("turn completes");
        assert_eq!(
            approver.calls, 0,
            "approver must not be called for malformed args on {tool_name}"
        );
        assert!(
            !executed,
            "executor must not be called for malformed args on {tool_name}"
        );
        assert_eq!(res.tool_trace.len(), 1);
        assert!(!res.tool_trace[0].approved);
        assert!(!res.tool_trace[0].ok);
        let _ = srv.join();
    }
}

#[test]
fn probe_project_rejects_unapproved_paths_and_traversal() {
    for bad in [
        ".",
        "..",
        "../ui_automation",
        "fixtures",
        "fixtures/unknown",
        "fixtures/web/../tauri",
        r"C:\Windows",
    ] {
        let err =
            super::tools::ToolRegistry::execute("probe_project", &json!({ "project_dir": bad }))
                .expect_err("unapproved probe_project path must fail");
        assert!(
            err.contains("approved") || err.contains("traversal") || err.contains("redirected"),
            "unexpected error for {bad}: {err}"
        );
    }

    let ok = super::tools::ToolRegistry::execute(
        "probe_project",
        &json!({ "project_dir": "fixtures/web" }),
    )
    .expect("approved synthetic fixture must succeed");
    assert!(ok.contains("qa-forge-web-fixture"));
}

#[test]
fn auto_deny_all_denies_even_readonly_tools_with_no_side_effects() {
    let (base, srv) = spawn_mock_http_server(vec![
        json!({
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": [{ "function": { "name": "pilot_report", "arguments": {} } }]
            }
        })
        .to_string(),
        json!({
            "message": { "role": "assistant", "content": "Denied" }
        })
        .to_string(),
    ]);
    let cfg =
        ProviderConfig::with_test_endpoint(ProviderKind::Ollama, "llama3.2", base, false, None);
    let mut sess = AgentSession::new(MultiProviderClient::new(cfg), true);
    let mut approver = AutoDenyAll;
    let mut executed = false;
    let res = sess
        .run_turn_with_executor("read report", &mut approver, |_, _| {
            executed = true;
            Ok("must not run".into())
        })
        .expect("turn completes");
    assert!(!executed);
    assert_eq!(res.tool_trace.len(), 1);
    assert!(!res.tool_trace[0].approved);
    assert!(res.tool_trace[0].summary.contains("denied"));
    let _ = srv.join();
}

#[test]
fn auto_approve_readonly_denies_source_index_and_business_oracle() {
    for tool_name in ["source_index", "business_oracle"] {
        let def = super::tools::ToolRegistry::find(tool_name).expect("tool exists");
        assert!(!def.read_only, "{tool_name} must not be read_only");
        assert!(def.requires_approval, "{tool_name} must require approval");

        let (base, srv) = spawn_mock_http_server(vec![
            json!({
                "message": {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{ "function": { "name": tool_name, "arguments": {} } }]
                }
            })
            .to_string(),
            json!({
                "message": { "role": "assistant", "content": "Denied mutating tool" }
            })
            .to_string(),
        ]);
        let cfg =
            ProviderConfig::with_test_endpoint(ProviderKind::Ollama, "llama3.2", base, false, None);
        let mut sess = AgentSession::new(MultiProviderClient::new(cfg), true);
        let mut approver = AutoApproveReadOnly;
        let mut executed = false;
        let res = sess
            .run_turn_with_executor("run tool", &mut approver, |_, _| {
                executed = true;
                Ok("must not run".into())
            })
            .expect("turn completes");
        assert!(!executed, "{tool_name} must not execute without approval");
        assert_eq!(res.tool_trace.len(), 1);
        assert!(!res.tool_trace[0].approved);
        assert!(res.tool_trace[0].summary.contains("denied"));
        let _ = srv.join();
    }
}

#[test]
fn refused_ollama_connection_identifies_the_service() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("reserve loopback port");
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let config = ProviderConfig::with_test_endpoint(
        ProviderKind::Ollama,
        "mock",
        format!("http://{addr}"),
        false,
        None,
    );
    let mut session = AgentSession::new(MultiProviderClient::new(config), true);
    let error = session
        .run_turn("check pilot", &mut AutoDenyAll)
        .unwrap_err();
    assert!(
        error.contains(&format!("Ollama service is unreachable at {addr}")),
        "{error}"
    );
}

#[test]
fn tool_output_bounded_by_bytes_and_errors_sanitized() {
    // Multi-byte UTF-8 ('€' is 3 bytes): 10,000 chars = 30,000 bytes > 16 KiB.
    let big_utf8 = "€".repeat(10_000);
    let bounded = super::tools::bound_output_bytes(big_utf8, super::tools::MAX_TOOL_OUTPUT_BYTES);
    assert!(bounded.len() <= super::tools::MAX_TOOL_OUTPUT_BYTES);
    assert!(bounded.ends_with("\n...[truncated]"));

    let (base, srv) = spawn_mock_http_server(vec![
        json!({
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": [{ "function": { "name": "pilot_report", "arguments": {} } }]
            }
        })
        .to_string(),
        json!({
            "message": { "role": "assistant", "content": "Done" }
        })
        .to_string(),
    ]);
    let cfg =
        ProviderConfig::with_test_endpoint(ProviderKind::Ollama, "llama3.2", base, false, None);
    let mut sess = AgentSession::new(MultiProviderClient::new(cfg), true);
    let mut approver = AutoApproveReadOnly;
    let raw_err = format!("line1\nline2\r\t{} failed", env!("CARGO_MANIFEST_DIR"));
    let res = sess
        .run_turn_with_executor("trigger error", &mut approver, |_, _| Err(raw_err.clone()))
        .expect("turn completes");
    assert_eq!(res.tool_trace.len(), 1);
    assert!(!res.tool_trace[0].ok);
    let summary = &res.tool_trace[0].summary;
    assert!(!summary.contains('\n'));
    assert!(!summary.contains('\r'));
    assert!(!summary.contains(env!("CARGO_MANIFEST_DIR")));
    assert!(summary.contains("<repo>"));
    let _ = srv.join();
}

#[test]
fn nvidia_nim_provider_uses_openai_completions_format_and_strict_host_allowlist() {
    use super::provider::ProviderAdapter;
    assert_eq!(ProviderKind::parse("nvidia").unwrap(), ProviderKind::Nvidia);
    assert_eq!(
        ProviderKind::Nvidia.default_key_env(),
        Some("NVIDIA_API_KEY")
    );
    let (base, srv) = spawn_mock_http_server(vec![
        json!({
            "choices": [{
                "message": { "role": "assistant", "content": "NVIDIA NIM done" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 11, "completion_tokens": 3 }
        })
        .to_string(),
    ]);
    let cfg = ProviderConfig::with_test_endpoint(
        ProviderKind::Nvidia,
        "meta/llama-3.1-70b-instruct",
        base,
        true,
        Some("nvapi-test-token".into()),
    );
    let mut sess = AgentSession::new(MultiProviderClient::new(cfg), false);
    let mut approver = AutoApproveReadOnly;
    let res = sess
        .run_turn_with_executor("ping", &mut approver, |_, _| Ok("ok".into()))
        .expect("nvidia turn");
    assert_eq!(res.reply, "NVIDIA NIM done");
    let reqs = srv.join().expect("join nvidia");
    assert!(reqs[0].contains("Authorization: Bearer nvapi-test-token"));
    assert!(reqs[0].contains("\"enable_thinking\":false"), "{}", reqs[0]);

    let bad_cfg = ProviderConfig::with_test_endpoint(
        ProviderKind::Nvidia,
        "meta/llama-3.1-70b-instruct",
        "https://evil.example.com/v1",
        true,
        Some("nvapi-test-token".into()),
    );
    let err = MultiProviderClient::new(bad_cfg)
        .complete(
            "sys",
            &[super::provider::ChatMessage::user("hi")],
            &[],
            "synthetic",
        )
        .unwrap_err();
    assert!(err.contains("integrate.api.nvidia.com"), "{err}");
}

#[test]
fn gemini_vertex_express_aq_key_routes_to_aiplatform_and_rejects_arbitrary_vertex_paths() {
    use super::provider::ProviderAdapter;
    let dir = std::env::temp_dir().join("qa_forge_vertex_aq_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let dotenv = dir.join(".env");
    std::fs::write(
        &dotenv,
        "QA_AI_PROVIDER=gemini\nGEMINI_API_KEY=AQ.SyntheticExpressKey12345\nQA_GEMINI_API_BASE=https://generativelanguage.googleapis.com/v1beta\nQA_AI_ALLOW_CLOUD=true\nQA_AI_ALLOWED_PROVIDERS=gemini\n",
    )
    .expect("write dotenv");
    let cfg = ProviderConfig::from_env_and_dotenv(None, None, Some(&dotenv)).expect("load");
    assert_eq!(cfg.api_base, crate::ai::DEFAULT_VERTEX_EXPRESS_API_BASE);
    let _ = std::fs::remove_dir_all(&dir);

    let bad_vertex = ProviderConfig::with_test_endpoint(
        ProviderKind::Gemini,
        crate::ai::DEFAULT_GEMINI_MODEL,
        "https://aiplatform.googleapis.com/v1/projects/other",
        true,
        Some("AQ.SyntheticExpressKey12345".into()),
    );
    let err = MultiProviderClient::new(bad_vertex)
        .complete(
            "sys",
            &[super::provider::ChatMessage::user("hi")],
            &[],
            "synthetic",
        )
        .unwrap_err();
    assert!(err.contains("/v1/publishers/google"), "{err}");
}

#[test]
fn agy_acp_is_default_and_legacy_agy_cli_migrates() {
    use super::provider::{ChatMessage, ProviderAdapter};

    assert_eq!(
        ProviderKind::parse("agy_acp").unwrap(),
        ProviderKind::AgyAcp
    );
    assert_eq!(ProviderKind::parse("agy").unwrap(), ProviderKind::AgyAcp);
    assert_eq!(
        ProviderKind::parse("antigravity").unwrap(),
        ProviderKind::AgyAcp
    );
    assert_eq!(ProviderKind::parse("acp").unwrap(), ProviderKind::AcpAgent);
    assert_eq!(ProviderKind::parse("gpt").unwrap(), ProviderKind::OpenAi);
    assert_eq!(
        ProviderKind::parse("claude").unwrap(),
        ProviderKind::Anthropic
    );
    assert_eq!(
        ProviderKind::parse("local_models").unwrap(),
        ProviderKind::LocalModel
    );
    assert!(ProviderKind::LocalModel.is_local());
    assert!(!ProviderKind::AgyAcp.is_local());
    assert!(!ProviderKind::AcpAgent.is_local());
    assert!(ProviderKind::parse("agy_cli").is_err());
    assert_eq!(ProviderKind::AgyAcp.default_key_env(), None);

    let dir = std::env::temp_dir().join("qa_forge_default_provider_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let dotenv = dir.join(".env");
    std::fs::write(&dotenv, "QA_AI_ALLOW_CLOUD=false\n").expect("write dotenv");
    if std::env::var_os("QA_AI_PROVIDER").is_none() {
        let cfg = ProviderConfig::from_env_and_dotenv(None, None, Some(&dotenv)).expect("default");
        assert_eq!(cfg.provider, ProviderKind::AgyAcp);
        if std::env::var_os("QA_AGY_MODEL").is_none() {
            assert_eq!(cfg.model, "gemini-4-hydrogen-low");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);

    // Legacy QA_AI_PROVIDER=agy_cli in .env auto-migrates to AgyAcp when no Studio override is active.
    let legacy_dir = std::env::temp_dir().join("qa_forge_legacy_agy_cli_env_test");
    let _ = std::fs::remove_dir_all(&legacy_dir);
    std::fs::create_dir_all(&legacy_dir).expect("mkdir");
    let legacy_dotenv = legacy_dir.join(".env");
    std::fs::write(
        &legacy_dotenv,
        "QA_AI_PROVIDER=agy_cli\nQA_AI_ALLOWED_PROVIDERS=gemini,agy_cli\nQA_AI_ALLOW_CLOUD=true\n",
    )
    .expect("write legacy dotenv");
    let migrated =
        ProviderConfig::from_env_and_dotenv(None, None, Some(&legacy_dotenv)).expect("migrate");
    assert_eq!(migrated.provider, ProviderKind::AgyAcp);
    assert!(migrated.allowed_providers.iter().any(|p| p == "agy_acp"));
    let _ = std::fs::remove_dir_all(&legacy_dir);

    for kind in [ProviderKind::AgyAcp, ProviderKind::AcpAgent] {
        let denied = ProviderConfig::with_test_endpoint(
            kind,
            kind.default_model(),
            kind.default_api_base(),
            false,
            None,
        );
        let err = MultiProviderClient::new(denied)
            .complete("sys", &[ChatMessage::user("hi")], &[], "synthetic")
            .unwrap_err();
        assert!(err.contains("cloud egress denied"), "{err}");
    }
}

#[test]
fn local_models_provider_uses_loopback_openai_format_without_cloud_egress() {
    let (base, srv) = spawn_mock_http_server(vec![
        json!({
            "choices": [{
                "message": { "role": "assistant", "content": "Local model done" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 9, "completion_tokens": 4 }
        })
        .to_string(),
    ]);
    let cfg = ProviderConfig::with_test_endpoint(
        ProviderKind::LocalModel,
        "qwen2.5-coder",
        base,
        false,
        None,
    );
    let mut sess = AgentSession::new(MultiProviderClient::new(cfg), true);
    let mut approver = AutoApproveReadOnly;
    let res = sess
        .run_turn_with_executor("ping", &mut approver, |_, _| Ok("ok".into()))
        .expect("local_models turn");
    assert_eq!(res.reply, "Local model done");
    let reqs = srv.join().expect("join local_models");
    assert!(reqs[0].contains("POST /chat/completions"), "{}", reqs[0]);
}

#[test]
fn acp_pool_reuses_persistent_process_handles_permissions_and_evicts_crashed_worker() {
    use super::acp::{
        AcpLaunchSpec, AcpPool, AcpSelection, build_acp_prompt, run_acp_turn_with_pool,
        run_acp_turn_with_pool_and_mcp,
    };
    use super::provider::ChatMessage;
    use std::sync::Mutex;

    let prompt =
        build_acp_prompt("Return JSON only", &[ChatMessage::user("Plan QA")], &[]).unwrap();
    assert!(prompt.contains("Return JSON only"));
    assert!(prompt.contains("Plan QA"));

    let dir = std::env::temp_dir().join(format!("qa_forge_acp_mock_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let script = dir.join("mock_acp.py");
    std::fs::write(
        &script,
        r#"import json, os, sys
init_count = 0
session_seq = 0
selected_model = None
selected_reasoning = None
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        init_count += 1
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"sessionCapabilities": {"close": {}}, "promptCapabilities": {"image": True}}
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        session_seq += 1
        selected_model = "model-a"
        selected_reasoning = "low"
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "sessionId": f"sess-{session_seq}",
                "configOptions": [{
                    "id": "models",
                    "category": "model",
                    "currentValue": "model-a",
                    "options": [{"value": "model-a"}, {"value": "model-b"}]
                }, {
                    "id": "effort",
                    "category": "thought_level",
                    "currentValue": "low",
                    "options": [{"value": "low"}]
                }]
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/set_config_option":
        params = msg["params"]
        if params["configId"] == "models":
            selected_model = params["value"]
            assert selected_model == "model-b"
            result = {"configOptions": [
                {"id": "models", "category": "model", "currentValue": "model-b",
                 "options": [{"value": "model-a"}, {"value": "model-b"}]},
                {"id": "effort", "category": "thought_level", "currentValue": "low",
                 "options": [{"group": "reasoning", "name": "Reasoning",
                              "options": [{"value": "low"}, {"value": "high"}]}]}
            ]}
        else:
            assert params["configId"] == "effort" and selected_model == "model-b"
            selected_reasoning = params["value"]
            assert selected_reasoning == "high"
            result = {"configOptions": [
                {"id": "effort", "category": "thought_level", "currentValue": "high",
                 "options": [{"value": "low"}, {"value": "high"}]}
            ]}
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": result}) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        text = msg["params"]["prompt"][0]["text"]
        if "inspect test PNG" in text:
            import base64
            blocks = msg["params"]["prompt"]
            assert len(blocks) == 2 and blocks[1]["type"] == "image"
            assert blocks[1]["mimeType"] == "image/png"
            assert base64.b64decode(blocks[1]["data"]).startswith(bytes([137,80,78,71,13,10,26,10]))
        if "hello 1" in text:
            assert (selected_model, selected_reasoning) == ("model-b", "high")
        if "CRASH_NOW" in text:
            sys.stderr.write("simulated crash\n")
            sys.stderr.flush()
            sys.exit(2)
        # Verify agent->client permission request is denied cleanly before answering
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": 900 + session_seq,
            "method": "session/request_permission",
            "params": {
                "sessionId": msg["params"]["sessionId"],
                "options": [
                    {"optionId": "allow_once", "kind": "allow_once"},
                    {"optionId": "reject_once", "kind": "reject_once"}
                ]
            }
        }) + "\n")
        sys.stdout.flush()
        perm_reply = json.loads(sys.stdin.readline())
        assert perm_reply["result"]["outcome"]["optionId"] == "reject_once"
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": msg["params"]["sessionId"], "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "hidden"}}}
        }) + "\n")
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": "different-session", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "foreign"}}}
        }) + "\n")
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": msg["params"]["sessionId"], "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"pid={os.getpid()} init={init_count} sess={session_seq}"}}}
        }) + "\n")
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {"stopReason": "end_turn", "usage": {"inputTokens": 21, "outputTokens": 7, "thoughtTokens": 3}}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/close":
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {}}) + "\n")
        sys.stdout.flush()
"#,
    )
    .expect("write mock acp");

    let spec = AcpLaunchSpec {
        codex_read_only: false,
        program: std::path::PathBuf::from("python"),
        args: vec![script.to_string_lossy().into_owned()],
    };
    let pool = Mutex::new(AcpPool::default());

    let turn1 = run_acp_turn_with_pool_and_mcp(
        &pool,
        &spec,
        AcpSelection {
            model: "model-b",
            reasoning: Some("high"),
        },
        10_000,
        "sys",
        &[ChatMessage::user("hello 1")],
        &[],
        &[],
        None,
    )
    .expect("turn 1");
    assert!(turn1.text.contains("init=1 sess=1"), "{}", turn1.text);
    assert_eq!(turn1.usage.input_tokens, 21);
    assert_eq!(turn1.usage.output_tokens, 7);
    assert_eq!(turn1.usage.reasoning_tokens, 3);

    let turn2 = run_acp_turn_with_pool(
        &pool,
        &spec,
        "model-b",
        10_000,
        "sys",
        &[ChatMessage::user("hello 2")],
        &[],
    )
    .expect("turn 2");
    // Same warm child process (`init=1` and same `pid=...`), second session (`sess=2`)
    let pid1 = turn1.text.split_whitespace().next().unwrap();
    let pid2 = turn2.text.split_whitespace().next().unwrap();
    assert_eq!(pid1, pid2, "ACP worker should be reused across turns");
    assert!(turn2.text.contains("init=1 sess=2"), "{}", turn2.text);

    // Crashed worker returns an error and is evicted from the pool
    let crash_err = run_acp_turn_with_pool(
        &pool,
        &spec,
        "model-b",
        10_000,
        "sys",
        &[ChatMessage::user("CRASH_NOW")],
        &[],
    )
    .expect_err("crash must error");
    assert!(
        crash_err.contains("closed connection") || crash_err.contains("simulated crash"),
        "{crash_err}"
    );

    // Next turn respawns a fresh ACP worker cleanly
    let turn3 = run_acp_turn_with_pool(
        &pool,
        &spec,
        "model-b",
        10_000,
        "sys",
        &[ChatMessage::user("hello 3")],
        &[],
    )
    .expect("turn 3 after respawn");
    assert!(turn3.text.contains("init=1 sess=1"), "{}", turn3.text);

    let disallowed = run_acp_turn_with_pool_and_mcp(
        &pool,
        &spec,
        AcpSelection {
            model: "model-a",
            reasoning: Some("high"),
        },
        10_000,
        "sys",
        &[ChatMessage::user("This prompt must not be sent")],
        &[],
        &[],
        None,
    )
    .expect_err("reject a reasoning level outside the selected model's catalog");
    assert!(
        disallowed.contains("reasoning level is unavailable"),
        "{disallowed}"
    );

    let progress = crate::run_progress::RunProgress::default();
    progress
        .qa_provider_config(|| {
            Ok(ProviderConfig::with_test_endpoint(
                ProviderKind::AcpAgent,
                "model-b",
                "acp://synthetic-test",
                false,
                None,
            ))
        })
        .expect("pin synthetic provider");
    let scenario_turn = |progress: &crate::run_progress::RunProgress, message| {
        run_acp_turn_with_pool_and_mcp(
            &pool,
            &spec,
            AcpSelection {
                model: "model-b",
                reasoning: None,
            },
            10_000,
            "Same task instructions",
            &[message],
            &[],
            &[],
            Some(progress),
        )
        .expect("synthetic ACP turn")
    };
    let first = scenario_turn(&progress, ChatMessage::user("Read initial state"));
    let second = scenario_turn(&progress, ChatMessage::user("Read updated state"));
    assert_eq!(
        first.text, second.text,
        "worker and native session should match"
    );
    assert!(first.usage.reported);
    assert!(
        !second.usage.reported,
        "extension counter scope is unspecified after continuation"
    );
    let mut image = ChatMessage::user("inspect test PNG");
    image.image = Some(super::provider::PromptImage(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a91sAAAAASUVORK5CYII=".into(),
    ));
    let visual = scenario_turn(&progress, image);
    assert_ne!(
        second.text, visual.text,
        "image must use a separate native session"
    );

    drop(pool);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b06_acp_keeps_latest_objective_and_decisive_result() {
    use super::provider::{ChatMessage, ToolCall};
    let messages = [
        ChatMessage::user("倉庫🧾".repeat(12_000)),
        ChatMessage::user("Which day ends eligibility?"),
        ChatMessage::assistant(
            "",
            vec![ToolCall::new(
                "latest".into(),
                "pilot_report".into(),
                json!({}),
            )],
        ),
        ChatMessage::tool_result(
            "latest",
            "pilot_report",
            r#"{"citation":"refund.md:2","text":"Eligible through day 7. VIOLET731"}"#,
        ),
    ];
    let prompt = super::acp::build_acp_prompt("Read evidence", &messages, &[]).unwrap();
    let objective = prompt.contains("Which day ends eligibility?");
    let cited = prompt.contains("refund.md:2") && prompt.contains("VIOLET731");
    let correlated = prompt.contains("\"latest\"");
    eprintln!(
        "B06 ACP chars={} objective={objective} cited={cited} correlated={correlated}",
        prompt.chars().count()
    );
    assert!(prompt.chars().count() <= 32_000 && objective && cited && correlated);
    assert!(prompt.contains("omitted 1 earlier messages"));
}

#[test]
fn acp_roundtrips_tool_calls_and_requires_attached_mcp_for_permissions() {
    use super::acp::{
        AcpLaunchSpec, AcpPool, AcpSelection, build_acp_prompt, run_acp_turn_with_pool_and_mcp,
    };
    use super::provider::ChatMessage;
    use super::tools::ToolRegistry;
    use std::sync::Mutex;

    let tools = vec![
        ToolRegistry::definitions()
            .into_iter()
            .find(|t| t.name == "pilot_report")
            .expect("pilot_report tool"),
    ];
    let prompt =
        build_acp_prompt("Use tools.", &[ChatMessage::user("Check pilot")], &tools).unwrap();
    assert!(prompt.contains("\"tool_calls\""));
    assert!(prompt.contains("pilot_report"));

    let dir = std::env::temp_dir().join(format!("qa_forge_acp_tools_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let script = dir.join("mock_acp_tools.py");
    std::fs::write(
        &script,
        r#"import json, sys
session_seq = 0
attached_mcp = False
for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"protocolVersion":1}}), flush=True)
    elif method == "session/new":
        session_seq += 1
        attached_mcp = bool(msg["params"]["mcpServers"])
        if attached_mcp:
            assert msg["params"]["mcpServers"][0]["name"] == "qa-forge-knowledge"
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"sessionId":f"s-{session_seq}"}}), flush=True)
    elif method == "session/prompt":
        sid = msg["params"]["sessionId"]
        # A provider-controlled name does not grant permission.
        print(json.dumps({
            "jsonrpc":"2.0","id":9001,"method":"session/request_permission",
            "params":{"sessionId":sid,"toolCall":{"name":"mcp_qa-forge-knowledge_list_skills"},"options":[{"kind":"allow_once","optionId":"allow1"},{"kind":"reject_once","optionId":"deny1"}]}
        }), flush=True)
        r1 = json.loads(sys.stdin.readline())
        assert r1["result"]["outcome"]["optionId"] == "deny1", r1

        print(json.dumps({
            "jsonrpc":"2.0","id":9002,"method":"session/request_permission",
            "params":{"sessionId":sid,"toolCall":{"name":"run_command"},"options":[{"kind":"allow_once","optionId":"allow2"},{"kind":"reject_once","optionId":"deny2"}]}
        }), flush=True)
        r2 = json.loads(sys.stdin.readline())
        assert r2["result"]["outcome"]["optionId"] == "deny2", r2

        text = msg["params"]["prompt"][0]["text"]
        if "source-A" in text:
            assert text.index("source-A") < text.index("source-B")
            assert 'id "c1"' in text and 'id "c2"' in text
            reply = "Both sources verified"
        else:
            reply = json.dumps({"tool_calls":[{"id":"c1","name":"pilot_report","arguments":{}},{"id":"c2","name":"pilot_report","arguments":{}}]})
        print(json.dumps({
            "jsonrpc":"2.0","method":"session/update",
            "params":{"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":reply}}}
        }), flush=True)
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"stopReason":"end_turn"}}), flush=True)
"#,
    )
    .expect("write mock acp tools");

    let spec = AcpLaunchSpec {
        codex_read_only: false,
        program: std::path::PathBuf::from("python"),
        args: vec![script.to_string_lossy().into_owned()],
    };
    let pool = Mutex::new(AcpPool::default());
    let mcp = vec![serde_json::json!({
        "name": "qa-forge-knowledge",
        "command": "ui_automation",
        "args": ["mcp", "knowledge", "--scope", "qa"],
        "env": []
    })];

    for servers in [mcp.as_slice(), &[]] {
        let resp = run_acp_turn_with_pool_and_mcp(
            &pool,
            &spec,
            AcpSelection {
                model: "default",
                reasoning: None,
            },
            10_000,
            "sys",
            &[ChatMessage::user("Check pilot")],
            &tools,
            servers,
            None,
        )
        .expect("acp tool call turn");
        assert_eq!(resp.tool_calls.len(), 2);
        assert_eq!(resp.tool_calls[0].name, "pilot_report");
        assert_eq!(resp.finish_reason.as_deref(), Some("tool_calls"));
        let messages = [
            ChatMessage::user("Check pilot"),
            ChatMessage::assistant("", resp.tool_calls),
            ChatMessage::tool_result("c2", "pilot_report", "source-B"),
            ChatMessage::tool_result("c1", "pilot_report", "source-A"),
        ];
        let answer = run_acp_turn_with_pool_and_mcp(
            &pool,
            &spec,
            AcpSelection {
                model: "default",
                reasoning: None,
            },
            10000,
            "sys",
            &messages,
            &tools,
            servers,
            None,
        )
        .unwrap();
        assert_eq!(answer.text, "Both sources verified");
        eprintln!("B03 ACP prompts=2 reversed=true sources=2");
    }

    drop(pool);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn acp_refreshes_deadline_on_streaming_updates_and_times_out_when_stalled() {
    use super::acp::{AcpLaunchSpec, AcpPool, AcpSelection, run_acp_turn_with_pool_and_mcp};
    use super::provider::ChatMessage;
    use std::sync::Mutex;

    let dir = std::env::temp_dir().join(format!("qa_forge_acp_stream_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let script = dir.join("mock_acp_stream.py");
    std::fs::write(
        &script,
        r#"import json, pathlib, sys, time
session_seq = 0
for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"protocolVersion":1}}), flush=True)
    elif method == "session/new":
        session_seq += 1
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"sessionId":f"s-{session_seq}"}}), flush=True)
    elif method == "session/prompt":
        sid = msg["params"]["sessionId"]
        prompt_text = msg["params"]["prompt"][0]["text"]
        if "CANCEL_TEST" in prompt_text:
            print(json.dumps({
                "jsonrpc":"2.0","method":"session/update",
                "params":{"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"<think>private\n</think>Visible answer\n"}}}
            }), flush=True)
            cancel = json.loads(sys.stdin.readline())
            assert cancel["method"] == "session/cancel" and cancel["params"]["sessionId"] == sid
            pathlib.Path(__file__).with_suffix(".cancelled").write_text(sid)
            print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"stopReason":"cancelled"}}), flush=True)
            continue
        if "STALL_TEST" in prompt_text:
            time.sleep(3.2)
            continue
        for chunk in ["hel", "lo", " ", "world"]:
            time.sleep(0.7)
            print(json.dumps({
                "jsonrpc":"2.0","method":"session/update",
                "params":{"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":chunk}}}
            }), flush=True)
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"stopReason":"end_turn"}}), flush=True)
"#,
    )
    .expect("write mock acp stream");

    let spec = AcpLaunchSpec {
        codex_read_only: false,
        program: std::path::PathBuf::from("python"),
        args: vec![script.to_string_lossy().into_owned()],
    };
    let pool = Mutex::new(AcpPool::default());

    let ok_resp = run_acp_turn_with_pool_and_mcp(
        &pool,
        &spec,
        AcpSelection {
            model: "default",
            reasoning: None,
        },
        2_000,
        "sys",
        &[ChatMessage::user("STREAM_TEST")],
        &[],
        &[],
        None,
    )
    .expect("streaming chunks should refresh idle read deadline");
    assert_eq!(ok_resp.text, "hello world");

    let err = run_acp_turn_with_pool_and_mcp(
        &pool,
        &spec,
        AcpSelection {
            model: "default",
            reasoning: None,
        },
        2_000,
        "sys",
        &[ChatMessage::user("STALL_TEST")],
        &[],
        &[],
        None,
    )
    .expect_err("stalled turn should time out");
    assert!(
        err.to_string().to_lowercase().contains("timed out"),
        "unexpected error: {err}"
    );

    let progress = crate::run_progress::RunProgress::default();
    progress.enable_message_stream();
    let cancelled = thread::scope(|scope| {
        let stop = scope.spawn(|| {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            let preview = loop {
                if let Some(text) = progress.snapshot().message_preview {
                    break Some(text);
                }
                if std::time::Instant::now() >= deadline {
                    break None;
                }
                thread::sleep(Duration::from_millis(10));
            };
            progress.stop();
            assert_eq!(preview.as_deref(), Some("Visible answer"));
        });
        let result = run_acp_turn_with_pool_and_mcp(
            &pool,
            &spec,
            AcpSelection {
                model: "default",
                reasoning: None,
            },
            10_000,
            "sys",
            &[ChatMessage::user("CANCEL_TEST")],
            &[],
            &[],
            Some(&progress),
        );
        stop.join().expect("stop after receiving reply preview");
        result
    });
    assert_eq!(cancelled.unwrap_err(), "Request stopped.");
    assert!(
        script.with_extension("cancelled").is_file(),
        "adapter must receive session/cancel"
    );

    drop(pool);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b03_multicall_loopback_preserves_identity_and_positional_slots() {
    use super::provider::{ChatMessage, ProviderAdapter, ProviderKind::*};
    use serde_json::Value;
    for (kind, native) in [
        (Gemini, true),
        (Gemini, false),
        (Anthropic, true),
        (OpenAi, true),
        (Nvidia, true),
        (Ollama, false),
        (Ollama, true),
    ] {
        let pair = [
            ("one", "pilot_report", "source-A"),
            ("two", "incidents_read", "source-B"),
        ];
        let calls: Vec<_> = pair
            .iter()
            .map(|(id, name, _)| {
                let mut call = match kind {
                    Gemini => json!({"name":name,"args":{}}),
                    Anthropic => json!({"type":"tool_use","name":name,"input":{}}),
                    Ollama => json!({"function":{"name":name,"arguments":{}}}),
                    _ => json!({"type":"function","function":{"name":name,"arguments":"{}"}}),
                };
                if native {
                    call["id"] = json!(id);
                }
                if kind == Gemini {
                    json!({"functionCall":call,"thoughtSignature":format!("sig-{id}")})
                } else {
                    call
                }
            })
            .collect();
        let (first, second) = match kind {
            Gemini => (
                json!({"candidates":[{"content":{"parts":calls}}]}),
                json!({"candidates":[{"content":{"parts":[{"text":"done"}]}}]}),
            ),
            Anthropic => (
                json!({"content":calls}),
                json!({"content":[{"type":"text","text":"done"}]}),
            ),
            Ollama => (
                json!({"message":{"tool_calls":calls}}),
                json!({"message":{"content":"done"}}),
            ),
            _ => (
                json!({"choices":[{"message":{"tool_calls":calls}}]}),
                json!({"choices":[{"message":{"content":"done"}}]}),
            ),
        };
        let (base, server) = spawn_mock_http_server(vec![first.to_string(), second.to_string()]);
        let client = MultiProviderClient::new(ProviderConfig::with_test_endpoint(
            kind,
            "fixture",
            base,
            true,
            Some("synthetic".into()),
        ));
        let tools = super::tools::ToolRegistry::definitions();
        let mut history = vec![ChatMessage::user("Compare sources")];
        let calls = client
            .complete("sys", &history, &tools, "synthetic")
            .unwrap()
            .tool_calls;
        assert_eq!(calls.len(), 2);
        assert_ne!(calls[0].id, calls[1].id);
        history.push(ChatMessage::assistant("", calls.clone()));
        for (call, (id, name, source)) in calls.iter().zip(pair).rev() {
            if native {
                assert_eq!(call.id, id);
            }
            history.push(ChatMessage::tool_result(&call.id, name, source));
        }
        assert_eq!(
            client
                .complete("sys", &history, &tools, "synthetic")
                .unwrap()
                .text,
            "done"
        );
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        let wire: Value =
            serde_json::from_str(requests[1].split_once("\r\n\r\n").unwrap().1).unwrap();
        assert!(!wire.to_string().contains("internal-slot-"));
        for (i, (id, name, source)) in pair.iter().enumerate() {
            let result = match kind {
                Gemini => {
                    let part = &wire["contents"][1]["parts"][i];
                    assert_eq!(part["thoughtSignature"], format!("sig-{id}"));
                    let response = &wire["contents"][2]["parts"][i]["functionResponse"];
                    assert_eq!(response["name"], *name);
                    assert_eq!(response["response"]["result"], *source);
                    response.get("id")
                }
                Anthropic => {
                    let result = &wire["messages"][2]["content"][i];
                    assert_eq!(result["content"], *source);
                    result.get("tool_use_id")
                }
                _ => {
                    let result = wire["messages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|v| v["role"] == "tool" && v["content"] == *source)
                        .unwrap();
                    if kind == Ollama {
                        assert_eq!(wire["messages"][3 + i]["content"], *source);
                        assert_eq!(result["tool_name"], *name);
                    }
                    result.get("tool_call_id")
                }
            };
            assert_eq!(result.and_then(Value::as_str), native.then_some(*id));
        }
        history[2] = history[3].clone();
        assert!(super::provider::correlated(&history, true).is_err());
        eprintln!(
            "B03 {kind:?} native={native} requests=2 sources=2 reversed=true duplicate_rejected=true"
        );
    }
}

#[test]
fn b06_one_record_that_cannot_fit_reports_a_structured_limit() {
    let encoded =
        super::tools::bounded_json(json!({"records":[{"text":"x".repeat(20000)}]}), 16384);
    assert!(encoded.len() <= 16384);
    let value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(value["status"], "context_limit");
}
