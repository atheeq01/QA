use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use ui_automation::agent::{
    AgentSession, ApprovalHandler, AutoApproveReadOnly,
    provider::{
        ChatMessage, MultiProviderClient, ProviderAdapter, ProviderConfig, ProviderKind,
        ProviderResponse, ToolCall, ToolDefinition,
    },
};

const OBJECTIVE: &str = "Which day ends eligibility?";
fn call(id: &str, name: &str) -> Value {
    json!({"id":id,"type":"function","function":{"name":name,"arguments":"{}"}})
}
fn answer(content: &str) -> Value {
    json!({"choices":[{"message":{"role":"assistant","content":content},"finish_reason":"stop"}]})
}
fn request(stream: &mut TcpStream) -> Value {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(stream);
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
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; length.unwrap()];
    reader.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}

// Only assertion results leave the responder. An early rejection needs no follow-up.
fn exchange<T>(
    calls: Vec<Value>,
    follow: impl Fn(&[Value]) -> (u16, Value) + Send + 'static,
    run: impl FnOnce(MultiProviderClient) -> T,
) -> (T, usize) {
    exchange_config(calls, follow, |cfg| run(MultiProviderClient::new(cfg)))
}

fn exchange_config<T>(
    calls: Vec<Value>,
    follow: impl Fn(&[Value]) -> (u16, Value) + Send + 'static,
    run: impl FnOnce(ProviderConfig) -> T,
) -> (T, usize) {
    let start = Instant::now();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let stop = done.clone();
    let handle = thread::spawn(move || {
        let mut count = 0;
        while !stop.load(Ordering::Acquire) {
            assert!(start.elapsed() < Duration::from_secs(20));
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            count += 1;
            let payload = request(&mut stream);
            let messages = payload["messages"].as_array().unwrap();
            assert_eq!(messages[1]["content"], OBJECTIVE);
            let (code, body) = match count {
                1 => {
                    for c in &calls {
                        let name = &c["function"]["name"];
                        if name != "unknown_r2" {
                            assert!(
                                payload["tools"]
                                    .as_array()
                                    .unwrap()
                                    .iter()
                                    .any(|t| t["function"]["name"] == *name)
                            );
                        }
                    }
                    (
                        200,
                        json!({"choices":[{"message":{"role":"assistant","content":"","tool_calls":calls},"finish_reason":"tool_calls"}]}),
                    )
                }
                2 | 3 => follow(messages),
                _ => panic!("unexpected replay"),
            };
            let body = body.to_string();
            write!(stream,"HTTP/1.1 {code} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",if code==200{"OK"}else{"Bad Request"},body.len()).unwrap();
        }
        count
    });
    let client =
        ProviderConfig::with_test_endpoint(ProviderKind::LocalModel, "fixture", url, false, None);
    let result = run(client);
    done.store(true, Ordering::Release);
    let count = handle.join().unwrap();
    eprintln!(
        "loopback={count} elapsed_ms={}",
        start.elapsed().as_millis()
    );
    (result, count)
}
fn evidence() -> String {
    json!({"source":"refund.md:2","day":7,"marker":"VIOLET731"}).to_string()
}
fn read_result(message: &Value, id: &str) -> Value {
    assert_eq!(message["role"], "tool");
    assert_eq!(message["tool_call_id"], id);
    serde_json::from_str(message["content"].as_str().unwrap()).unwrap()
}

// The session is serial. Reorder only its two completed messages at the
// provider boundary, leaving every ID and result exactly as supplied.
struct ReverseResults(MultiProviderClient);
impl ProviderAdapter for ReverseResults {
    fn complete(
        &self,
        prompt: &str,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        class: &str,
    ) -> Result<ProviderResponse, String> {
        let mut history = messages.to_vec();
        if history.len() > 1 {
            assert_eq!(history.len(), 4);
            history.swap(2, 3);
        }
        self.0.complete(prompt, &history, tools, class)
    }
}

#[test]
fn b03_reverse_results_correlate_on_wire() {
    let calls = vec![
        call("alpha", "pilot_report"),
        call("incident", "incidents_read"),
    ];
    let (reply, count) = exchange(
        calls,
        |m| {
            assert_eq!(m.len(), 5);
            assert_eq!(m[2]["tool_calls"][0]["id"], "alpha");
            assert_eq!(m[2]["tool_calls"][1]["id"], "incident");
            let incident = read_result(&m[3], "incident");
            let rule = read_result(&m[4], "alpha");
            assert_eq!(incident["source"], "events:8");
            assert_eq!(rule["source"], "refund.md:2");
            assert_eq!(rule["marker"], "VIOLET731");
            (
                200,
                answer(&format!(
                    "Day {}, incidents {}",
                    rule["day"], incident["count"]
                )),
            )
        },
        |client| {
            let result = AgentSession::new(ReverseResults(client), true)
                .run_turn_with_executor(OBJECTIVE, &mut AutoApproveReadOnly, |name, _| {
                    Ok(match name {
                        "pilot_report" => evidence(),
                        "incidents_read" => json!({"source":"events:8","count":3}).to_string(),
                        _ => panic!("unexpected tool"),
                    })
                })
                .unwrap();
            assert_eq!(result.tool_trace.len(), 2);
            assert!(result.tool_trace.iter().all(|t| t.ok));
            result.reply
        },
    );
    assert_eq!(count, 2);
    assert_eq!(reply, "Day 7, incidents 3");
}

#[test]
fn b04_invalid_and_unknown_are_traced() {
    let mut invalid = call("bad", "incidents_read");
    invalid["function"]["arguments"] = json!(r#"{"run_id":4}"#);
    let (result, count) = exchange(
        vec![invalid, call("unknown", "unknown_r2")],
        |m| {
            assert_eq!(m.len(), 5);
            for (reply, id) in m[3..].iter().zip(["bad", "unknown"]) {
                assert_eq!(reply["tool_call_id"], id);
                assert!(!reply["content"].as_str().unwrap().is_empty());
            }
            (200, answer("Evidence unavailable"))
        },
        |client| {
            AgentSession::new(client, true).run_turn_with_executor(
                OBJECTIVE,
                &mut AutoApproveReadOnly,
                |_, _| panic!("unexpected execution"),
            )
        },
    );
    assert_eq!(count, 2);
    let result = result.unwrap();
    assert_eq!(result.tool_trace.len(), 2);
    assert!(
        result
            .tool_trace
            .iter()
            .all(|t| !t.ok && !t.approved && !t.summary.is_empty())
    );
}

struct FakeWriteApproval;
impl ApprovalHandler for FakeWriteApproval {
    fn approve(&mut self, tool: &ToolDefinition, _: &ToolCall) -> bool {
        assert_eq!(tool.name, "run_scenario");
        assert!(!tool.read_only);
        true
    }
}

#[test]
fn b04_uncertain_write_cannot_repeat_under_new_id() {
    let mut executions = 0;
    let (_, count) = exchange(
        vec![call("first", "run_scenario")],
        |messages| {
            if messages.len() == 4 {
                assert_eq!(messages[3]["tool_call_id"], "first");
                assert!(
                    messages[3]["content"]
                        .as_str()
                        .unwrap()
                        .contains("uncertain")
                );
                (
                    200,
                    json!({"choices":[{"message":{"role":"assistant","tool_calls":[call("retry","run_scenario")]},"finish_reason":"tool_calls"}]}),
                )
            } else {
                (200, answer("Evidence unavailable"))
            }
        },
        |client| {
            AgentSession::new(client, true).run_turn_with_executor(
                OBJECTIVE,
                &mut FakeWriteApproval,
                |_, _| {
                    executions += 1;
                    Err("uncertain simulated write".into())
                },
            )
        },
    );
    eprintln!("B04 retry simulated_writes={executions} requests={count}");
    assert_eq!(executions, 1);
}

#[test]
fn b04_rejects_malformed_ids_arguments_and_duplicate_writes() {
    let write = call("same", "run_scenario");
    let mut malformed = write.clone();
    malformed["function"]["arguments"] = json!("{");
    let mut wrong_type = write.clone();
    wrong_type["function"]["arguments"] = json!({"unexpected":true});
    let mut missing = write.clone();
    missing.as_object_mut().unwrap().remove("id");
    let mut failures = Vec::new();
    for (label, calls) in [
        ("malformed_json", vec![malformed]),
        ("argument_type", vec![wrong_type]),
        ("missing_id", vec![missing]),
        ("blank_id", vec![call(" ", "run_scenario")]),
        ("duplicate", vec![write.clone(), write.clone()]),
        (
            "same_operation",
            vec![write.clone(), call("different", "run_scenario")],
        ),
        (
            "mixed_unknown",
            vec![write.clone(), call("unknown", "unknown_r2")],
        ),
        (
            "mixed_invalid",
            vec![
                write.clone(),
                json!({"id":"later","function":{"name":"run_scenario","arguments":"[]"}}),
            ],
        ),
        ("whitespace_id", vec![call("a b", "run_scenario")]),
        (
            "numeric_id",
            vec![json!({"id":1,"function":{"name":"run_scenario","arguments":"{}"}})],
        ),
    ] {
        let mut executions = 0;
        let (turn, count) = exchange(
            calls,
            |_| (200, answer("Evidence unavailable")),
            |client| {
                AgentSession::new(client, true).run_turn_with_executor(
                    OBJECTIVE,
                    &mut FakeWriteApproval,
                    |_, _| {
                        executions += 1;
                        Err("uncertain simulated write".into())
                    },
                )
            },
        );
        let rejected = match turn {
            Err(e) => !e.is_empty(),
            Ok(result) => {
                !result.tool_trace.is_empty()
                    && result
                        .tool_trace
                        .iter()
                        .all(|t| !t.approved && !t.ok && !t.summary.is_empty())
            }
        };
        eprintln!("B04 {label} requests={count} simulated_writes={executions} rejected={rejected}");
        if executions != 0 || !rejected {
            failures.push(label);
        }
    }
    assert!(failures.is_empty(), "unsafe {failures:?}");
}

fn partial(code: u16, expected: &str) {
    let mut executions = 0;
    let ((turn, history), count) = exchange(
        vec![call("a", "pilot_report")],
        move |m| {
            assert_eq!(m.len(), 4);
            assert_eq!(read_result(&m[3], "a")["marker"], "VIOLET731");
            if code == 400 {
                (400, json!({"error":"SECRET_MARKER_DO_NOT_ECHO"}))
            } else {
                (200, answer(""))
            }
        },
        |client| {
            let mut session = AgentSession::new(client, true);
            let result =
                session.run_turn_with_executor(OBJECTIVE, &mut AutoApproveReadOnly, |_, _| {
                    executions += 1;
                    Ok(evidence())
                });
            (result, session.messages().to_vec())
        },
    );
    assert_eq!((count, executions), (2, 1));
    assert!(history.last().unwrap().content.contains("VIOLET731"));
    let (message, has_trace) = match turn {
        Err(error) => (error, false),
        Ok(out) => {
            assert_eq!(
                out.failure,
                Some(ui_automation::agent::Outcome::ProviderFailure)
            );
            assert_eq!(out.tool_trace[0].call_id, "a");
            assert!(!out.reply.contains("SECRET_MARKER_DO_NOT_ECHO"));
            assert!(out.reply.contains("[a]"));
            assert_eq!(
                out.tool_trace[0].status,
                ui_automation::agent::Outcome::Completed
            );
            (
                out.reply,
                out.tool_trace
                    .iter()
                    .any(|item| item.ok && item.tool_name == "pilot_report"),
            )
        }
    };
    eprintln!(
        "B05 status={code} calls={executions} marker_in_history=true visible_error={} returned_trace={has_trace}",
        message.contains(expected)
    );
    assert!(message.contains(expected) && !message.to_lowercase().contains("no match"));
    assert!(
        has_trace && message.contains("VIOLET731"),
        "turn lost partial evidence or trace"
    );
}
#[test]
fn b05_http_400_retains_partial_result() {
    partial(400, "HTTP 400");
}
#[test]
fn b05_empty_retains_partial_result() {
    partial(200, "no answer");
}

#[test]
fn b06_oversize_keeps_citation_and_objective() {
    let mut records = vec![json!({"text":"倉庫🧾".repeat(50)}); 100];
    records.push(json!({"citation":"refund.md:2","text":"Eligible through day 7. VIOLET731"}));
    let data = json!({"records":records}).to_string();
    assert!(data.len() > 16384);
    let (turn, count) = exchange(
        vec![call("last", "pilot_report")],
        |m| {
            assert_eq!(m[3]["tool_call_id"], "last");
            let content = m[3]["content"].as_str().unwrap();
            let parsed = serde_json::from_str::<Value>(content);
            eprintln!(
                "B06 objective=true id=last bytes={} parseable={} marker={}",
                content.len(),
                parsed.is_ok(),
                content.contains("VIOLET731")
            );
            assert!(content.len() <= 16384);
            let Ok(data) = parsed else {
                return (200, answer("Evidence unavailable"));
            };
            let Some(records) = data["records"].as_array() else {
                return (200, answer("Evidence unavailable"));
            };
            let decisive = records
                .iter()
                .find(|r| r["citation"] == "refund.md:2")
                .unwrap();
            assert_eq!(data["omitted"].as_u64(), Some((101 - records.len()) as u64));
            (200, answer(decisive["text"].as_str().unwrap()))
        },
        |client| {
            AgentSession::new(client, true).run_turn_with_executor(
                OBJECTIVE,
                &mut AutoApproveReadOnly,
                |_, _| Ok(data.clone()),
            )
        },
    );
    match turn {
        Ok(result) => {
            assert_eq!(count, 2);
            assert!(result.reply.contains("VIOLET731"));
        }
        Err(error) => assert!(error.contains("context") || error.contains("limit")),
    }
}

#[test]
fn b04_successful_write_cannot_repeat_by_changing_options() {
    let mut writes = 0;
    let (turn, count) = exchange(
        vec![call("one", "run_scenario")],
        |messages| {
            if messages.len() == 4 {
                let mut retry = call("two", "run_scenario");
                retry["function"]["arguments"] = json!(r#"{"broken_mode":"slow_search"}"#);
                (200, json!({"choices":[{"message":{"tool_calls":[retry]}}]}))
            } else {
                assert_eq!(messages[5]["tool_call_id"], "two");
                (200, answer("Repeat rejected"))
            }
        },
        |client| {
            AgentSession::new(client, true)
                .run_turn_with_executor(OBJECTIVE, &mut FakeWriteApproval, |_, _| {
                    writes += 1;
                    Ok("done".into())
                })
                .unwrap()
        },
    );
    assert_eq!((writes, count), (1, 3));
    assert_eq!(
        turn.tool_trace[1].status,
        ui_automation::agent::Outcome::Invalid
    );
}

#[test]
fn b04_rechecks_permission_for_distinct_valid_targets() {
    struct Once(usize);
    impl ApprovalHandler for Once {
        fn approve(&mut self, _: &ToolDefinition, _: &ToolCall) -> bool {
            self.0 += 1;
            self.0 == 1
        }
    }
    let calls = ["wpf", "winforms"].map(|target| {
        let mut item = call(target, "windows_smoke");
        item["function"]["arguments"] = json!(json!({"target":target}).to_string());
        item
    });
    let mut policy = Once(0);
    let mut writes = 0;
    let (turn, count) = exchange(
        calls.into(),
        |_| (200, answer("Denied second target")),
        |client| {
            AgentSession::new(client, true)
                .run_turn_with_executor(OBJECTIVE, &mut policy, |_, args| {
                    assert_eq!(args["target"], "wpf");
                    writes += 1;
                    Ok("done".into())
                })
                .unwrap()
        },
    );
    assert_eq!((policy.0, writes, count), (2, 1, 2));
    assert_eq!(
        turn.tool_trace[1].status,
        ui_automation::agent::Outcome::Denied
    );
}

#[test]
fn b05_transport_and_evidence_outcomes_are_independent() {
    use ui_automation::agent::Outcome::*;
    for (result, outcome, ok) in [
        (Ok(r#"{"hits":[{"source":"a"}]}"#), Matches, true),
        (Ok(r#"{"hits":[]}"#), Empty, true),
        (Ok(r#"{"status":"missing_index"}"#), MissingIndex, false),
        (Err("access denied"), Denied, false),
        (Err("execution failed"), ExecutionError, false),
        (Err("deadline exceeded"), Timeout, false),
        (Err("Request stopped."), Cancelled, false),
    ] {
        let mut executions = 0;
        let (turn, count) = exchange(
            vec![call("status", "pilot_report")],
            |_| (200, answer("Observed result")),
            |client| {
                AgentSession::new(client, true)
                    .run_turn_with_executor(OBJECTIVE, &mut AutoApproveReadOnly, |_, _| {
                        executions += 1;
                        result.map(str::to_owned).map_err(str::to_owned)
                    })
                    .unwrap()
            },
        );
        let trace = &turn.tool_trace[0];
        assert_eq!(
            (count, executions, trace.status, trace.ok, turn.failure),
            (2, 1, outcome, ok, None)
        );
        eprintln!("B05 outcome={outcome:?} requests={count} executions={executions} ok={ok}");
    }
}

#[test]
fn b05_advisory_preserves_real_approved_rule_and_failure() {
    use ui_automation::agent::{coordinator::run_advisory, specialists::route_prompt_at};
    let root = std::env::temp_dir().join(format!(
        "r2-advisory-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    ui_automation::runtime::set_host_data_root(&root).unwrap();
    let plan = route_prompt_at(&format!("@qe {OBJECTIVE}"), None, &root, &root);
    for code in [400, 200] {
        let mut lookup = call("rule", "search_knowledge");
        lookup["function"]["arguments"] = json!(r#"{"query":"invoice-fixture"}"#);
        let (turn, count) = exchange_config(
            vec![lookup],
            move |messages| {
                let value = read_result(&messages[3], "rule");
                assert_eq!(value["matched_rules"][0]["id"], "INV-01");
                assert!(!value.to_string().contains("INV-02"));
                (
                    code,
                    if code == 400 {
                        json!({"error":"SECRET_MARKER_DO_NOT_ECHO"})
                    } else {
                        answer("")
                    },
                )
            },
            |cfg| run_advisory(&plan, cfg).unwrap(),
        );
        let visible = serde_json::to_value(&turn).unwrap();
        assert_eq!(count, 2);
        assert_eq!(visible["failure"], "provider_failure");
        assert_eq!(turn.tool_trace.len(), 1);
        assert_eq!(visible["tool_trace"][0]["status"], "matches");
        assert_eq!(visible["tool_trace"][0]["call_id"], "rule");
        assert!(visible["tool_trace"][0]["arguments"].is_null());
        assert!(
            turn.reply.contains("INV-01")
                && turn
                    .reply
                    .contains(if code == 400 { "HTTP 400" } else { "no answer" })
        );
        assert!(
            !turn.reply.contains("INV-02") && !turn.reply.contains("SECRET_MARKER_DO_NOT_ECHO")
        );
        eprintln!(
            "B05 advisory code={code} requests={count} approved_lookup=1 draft=false trace=true partial=true"
        );
    }
}
