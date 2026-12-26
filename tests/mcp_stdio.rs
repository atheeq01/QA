use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_ui_automation")
}

struct McpChild {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl McpChild {
    fn spawn() -> Self {
        let mut child = Command::new(bin_path())
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn ui_automation mcp");

        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        Self {
            child,
            stdin: Some(stdin),
            stdout,
        }
    }

    fn send_raw_line(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        stdin.write_all(line.as_bytes()).expect("write line");
        stdin.write_all(b"\n").expect("write newline");
        stdin.flush().expect("flush stdin");
    }

    fn send_json(&mut self, msg: &Value) {
        let raw = serde_json::to_string(msg).expect("serialize request");
        self.send_raw_line(&raw);
    }

    fn read_json_line(&mut self) -> Value {
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).expect("read stdout line");
        assert!(n > 0, "expected JSON-RPC response line, got EOF");
        serde_json::from_str(&line)
            .unwrap_or_else(|err| panic!("stdout line was not valid JSON-RPC: {err}; raw={line:?}"))
    }

    fn initialize(&mut self) {
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {
                    "name": "mcp-stdio-test",
                    "version": "0.1.0"
                }
            }
        }));
        let init_resp = self.read_json_line();
        assert_eq!(init_resp["jsonrpc"], "2.0");
        assert_eq!(init_resp["id"], 1);
        assert_eq!(init_resp["result"]["protocolVersion"], "2025-11-25");
        assert!(init_resp["result"]["capabilities"]["tools"].is_object());
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "qa-forge");

        self.send_json(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
    }

    fn close_and_wait(mut self) -> std::process::Output {
        drop(self.stdin.take());
        let status = self.child.wait().expect("wait for mcp child");
        let mut remaining_stdout = String::new();
        let _ = std::io::Read::read_to_string(&mut self.stdout, &mut remaining_stdout);
        let mut stderr = Vec::new();
        if let Some(mut err_pipe) = self.child.stderr.take() {
            let _ = std::io::Read::read_to_end(&mut err_pipe, &mut stderr);
        }
        std::process::Output {
            status,
            stdout: remaining_stdout.into_bytes(),
            stderr,
        }
    }
}

#[test]
fn handshake_discovery_and_valid_tool_call_with_request_id_correlation() {
    let mut client = McpChild::spawn();
    client.initialize();

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": "list-req-42",
        "method": "tools/list",
        "params": {}
    }));
    let list_resp = client.read_json_line();
    assert_eq!(list_resp["jsonrpc"], "2.0");
    assert_eq!(list_resp["id"], "list-req-42");
    let tools = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "evaluate_outcomes");
    assert!(tools[0]["inputSchema"].is_object());
    assert!(tools[0]["outputSchema"].is_object());

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "tools/call",
        "params": {
            "name": "evaluate_outcomes",
            "arguments": {
                "schema_version": 1,
                "tests": [
                    { "name": "req_login", "required": true, "status": "passed" },
                    { "name": "opt_hint", "required": false, "status": "failed" }
                ]
            }
        }
    }));
    let call_resp = client.read_json_line();
    assert_eq!(call_resp["jsonrpc"], "2.0");
    assert_eq!(call_resp["id"], 99);
    assert_eq!(call_resp["result"]["isError"], false);
    assert_eq!(
        call_resp["result"]["structuredContent"]["aggregate_status"],
        "failed"
    );
    assert_eq!(call_resp["result"]["structuredContent"]["total_tests"], 2);
    assert_eq!(
        call_resp["result"]["structuredContent"]["counts"]["passed"],
        1
    );
    assert_eq!(
        call_resp["result"]["structuredContent"]["counts"]["failed"],
        1
    );
    let text_block = call_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    let parsed_text: Value = serde_json::from_str(text_block).expect("valid JSON text block");
    assert_eq!(parsed_text["aggregate_status"], "failed");

    let out = client.close_and_wait();
    assert!(
        out.status.success(),
        "expected clean EOF exit 0, stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stdout.is_empty(),
        "unexpected trailing stdout after responses: {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn rejects_tools_before_initialization_and_after_duplicate_initialize() {
    let mut client = McpChild::spawn();

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "tools/list"
    }));
    let pre_init = client.read_json_line();
    assert_eq!(pre_init["id"], 10);
    assert_eq!(pre_init["error"]["code"], -32600);

    client.initialize();

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25"
        }
    }));
    let dup_init = client.read_json_line();
    assert_eq!(dup_init["id"], 11);
    assert_eq!(dup_init["error"]["code"], -32600);

    let out = client.close_and_wait();
    assert!(out.status.success());
}

#[test]
fn handles_malformed_json_invalid_request_unknown_method_and_unknown_tool() {
    let mut client = McpChild::spawn();
    client.initialize();

    // Malformed JSON -> -32700 Parse error, server stays alive
    client.send_raw_line("{not valid json");
    let parse_err = client.read_json_line();
    assert_eq!(parse_err["jsonrpc"], "2.0");
    assert!(parse_err["id"].is_null());
    assert_eq!(parse_err["error"]["code"], -32700);

    // Invalid JSON-RPC version -> -32600 Invalid Request, preserves ID
    client.send_json(&json!({
        "jsonrpc": "1.0",
        "id": "bad-ver",
        "method": "tools/list"
    }));
    let ver_err = client.read_json_line();
    assert_eq!(ver_err["id"], "bad-ver");
    assert_eq!(ver_err["error"]["code"], -32600);

    // Unknown method -> -32601 Method not found, preserves null ID
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": null,
        "method": "resources/list"
    }));
    let method_err = client.read_json_line();
    assert!(method_err["id"].is_null());
    assert_eq!(method_err["error"]["code"], -32601);

    // Unknown tool -> -32602 Invalid params
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 77,
        "method": "tools/call",
        "params": {
            "name": "nonexistent_tool",
            "arguments": {}
        }
    }));
    let tool_err = client.read_json_line();
    assert_eq!(tool_err["id"], 77);
    assert_eq!(tool_err["error"]["code"], -32602);

    // Non-object arguments -> -32602 Invalid params
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 78,
        "method": "tools/call",
        "params": {
            "name": "evaluate_outcomes",
            "arguments": "not-an-object"
        }
    }));
    let args_err = client.read_json_line();
    assert_eq!(args_err["id"], 78);
    assert_eq!(args_err["error"]["code"], -32602);

    let out = client.close_and_wait();
    assert!(out.status.success());
}

#[test]
fn invalid_outcome_payload_returns_tool_error_result_without_crashing() {
    let mut client = McpChild::spawn();
    client.initialize();

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": "bad-payload-1",
        "method": "tools/call",
        "params": {
            "name": "evaluate_outcomes",
            "arguments": {
                "schema_version": 2,
                "tests": []
            }
        }
    }));
    let resp1 = client.read_json_line();
    assert_eq!(resp1["id"], "bad-payload-1");
    assert_eq!(resp1["result"]["isError"], true);
    assert!(
        resp1["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unsupported schema_version 2")
    );

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": "bad-payload-2",
        "method": "tools/call",
        "params": {
            "name": "evaluate_outcomes",
            "arguments": {
                "schema_version": 1,
                "tests": [
                    { "name": "dup", "required": true, "status": "passed" },
                    { "name": "dup", "required": true, "status": "passed" }
                ]
            }
        }
    }));
    let resp2 = client.read_json_line();
    assert_eq!(resp2["id"], "bad-payload-2");
    assert_eq!(resp2["result"]["isError"], true);
    assert!(
        resp2["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("duplicate test name")
    );

    // Server still handles a valid call afterwards
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": "valid-after-errors",
        "method": "tools/call",
        "params": {
            "name": "evaluate_outcomes",
            "arguments": {
                "schema_version": 1,
                "tests": [
                    { "name": "ok_test", "required": true, "status": "passed" }
                ]
            }
        }
    }));
    let resp3 = client.read_json_line();
    assert_eq!(resp3["id"], "valid-after-errors");
    assert_eq!(resp3["result"]["isError"], false);
    assert_eq!(
        resp3["result"]["structuredContent"]["aggregate_status"],
        "passed"
    );

    let out = client.close_and_wait();
    assert!(out.status.success());
}

#[test]
fn negative_errors_and_unknown_notifications_never_echo_untrusted_values() {
    let marker = "SECRET_MARKER_DO_NOT_ECHO";
    let mut client = McpChild::spawn();
    client.initialize();

    // 1. Invalid status in tools/call must not echo marker or raw serde_json error
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": "neg-invalid-status",
        "method": "tools/call",
        "params": {
            "name": "evaluate_outcomes",
            "arguments": {
                "schema_version": 1,
                "tests": [
                    { "name": "req_1", "required": true, "status": marker }
                ]
            }
        }
    }));
    let status_resp = client.read_json_line();
    assert_eq!(status_resp["id"], "neg-invalid-status");
    assert_eq!(status_resp["result"]["isError"], true);
    let status_text = status_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("error text");
    assert!(status_text.contains("invalid outcome payload"));
    assert!(!status_text.contains(marker));
    assert!(!status_text.contains("unknown variant"));
    assert!(
        !serde_json::to_string(&status_resp)
            .unwrap()
            .contains(marker)
    );

    // 2. Duplicate test name must not echo marker
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": "neg-dup-name",
        "method": "tools/call",
        "params": {
            "name": "evaluate_outcomes",
            "arguments": {
                "schema_version": 1,
                "tests": [
                    { "name": marker, "required": true, "status": "passed" },
                    { "name": marker, "required": false, "status": "failed" }
                ]
            }
        }
    }));
    let dup_resp = client.read_json_line();
    assert_eq!(dup_resp["id"], "neg-dup-name");
    assert_eq!(dup_resp["result"]["isError"], true);
    let dup_text = dup_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("error text");
    assert_eq!(dup_text, "duplicate test name");
    assert!(!dup_text.contains(marker));
    assert!(!serde_json::to_string(&dup_resp).unwrap().contains(marker));

    // 3. Unknown notification method must not emit stdout or echo marker to stderr
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "method": format!("notifications/{marker}")
    }));

    // Verify server stays alive and notification produced no stdout line
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": "after-unknown-notif",
        "method": "tools/list",
        "params": {}
    }));
    let list_resp = client.read_json_line();
    assert_eq!(list_resp["id"], "after-unknown-notif");
    assert!(!serde_json::to_string(&list_resp).unwrap().contains(marker));

    let out = client.close_and_wait();
    assert!(out.status.success());
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("ignoring unknown notification"));
    assert!(!stderr.contains(marker));
}

#[test]
fn custom_mcp_accepts_standard_meta_on_tools_call_and_rejects_bogus_params() {
    let mut child = Command::new(bin_path())
        .args(["mcp", "knowledge", "--scope", "qa"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn custom knowledge mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

    let send = |stdin: &mut ChildStdin, val: Value| {
        let line = serde_json::to_string(&val).unwrap();
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    };
    let read = |stdout: &mut BufReader<ChildStdout>| -> Value {
        let mut line = String::new();
        assert!(stdout.read_line(&mut line).unwrap() > 0);
        serde_json::from_str(&line).unwrap()
    };

    send(
        &mut stdin,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"acp-test","version":"1.0"}}}),
    );
    let _ = read(&mut stdout);
    send(
        &mut stdin,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );

    // Standard MCP clients (including agy acp) include `_meta` in `tools/call` params.
    send(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "list_skills",
                "arguments": {},
                "_meta": { "progressToken": "p-1" }
            }
        }),
    );
    let ok_resp = read(&mut stdout);
    assert_eq!(ok_resp["id"], 2);
    assert!(ok_resp["error"].is_null(), "unexpected error: {ok_resp}");
    assert_ne!(ok_resp["result"]["isError"], true);

    // Arbitrary unknown params fields must still fail closed.
    send(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "list_skills",
                "arguments": {},
                "bogusField": 123
            }
        }),
    );
    let err_resp = read(&mut stdout);
    assert_eq!(err_resp["id"], 3);
    assert_eq!(err_resp["error"]["code"], -32602);

    for (id, arguments) in [
        (4, json!({"category": 7})),
        (5, json!({"unexpected": true})),
    ] {
        send(
            &mut stdin,
            json!({
                "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": "list_skills", "arguments": arguments},
            }),
        );
        let response = read(&mut stdout);
        assert_eq!(response["id"], id);
        assert_eq!(response["error"]["code"], -32602, "{response}");
    }

    drop(stdin);
    assert!(child.wait().unwrap().success());
}
