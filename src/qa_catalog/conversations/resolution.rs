use super::{Turn, bounded};
use crate::dynamic_runner::{near_word, targeted_control};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize)]
pub(super) struct WorkingMemory {
    sequence: u32,
    goal: String,
    run_id: Option<String>,
    control: Option<String>,
    expected_route: Option<String>,
    observed_route: Option<String>,
    failed_assertion: Option<String>,
    #[serde(default)]
    last_verdict: Option<String>,
    #[serde(default)]
    blocker: Option<String>,
    #[serde(default)]
    preflight_blocked_only: bool,
    revision: Option<String>,
    evidence_directory: Option<String>,
    execution: Value,
}

#[cfg(test)]
#[test]
fn contextual_execution_and_safe_retry_reproduce_the_reported_routes() {
    use crate::agent::{ChatIntent, chat_intent};
    let run = |id, goal: &str, control: Option<&str>| Turn {
        id,
        request: goal.into(),
        progress: None,
        reply: Some(
            json!({"workflowRequest":goal,"workflow":{"run_id":format!("run-{id}"),"steps":[{"checks":[{"target_control":control}]}]}}),
        ),
    };
    let baseline = [run(0, "check the add oreder button", Some("Create Order"))];
    for (goal, next) in [
        (
            "can you test the my create order button",
            "now make the order",
        ),
        (
            "Test the Create reservation button",
            "now submit the reservation",
        ),
    ] {
        let saved = [run(1, goal, None)];
        let request = resolve(next, &saved, None).unwrap();
        assert!(!request.execute && request.requires_review);
        let response = local_response(&request).unwrap();
        let compose = response["compose"].as_str().unwrap();
        assert!(compose.contains(next) && compose.contains(goal));
        assert!(resolve("now make the sandwich", &saved, None).is_none());
    }
    assert_eq!(chat_intent("ok then check that"), ChatIntent::Conversation);
    assert_eq!(chat_intent("try againg"), ChatIntent::Conversation);
    assert!(crate::dynamic_runner::matches_target_control(
        "check the add oreder button",
        "Create Order"
    ));
    let check = resolve("ok then check that", &baseline, None).unwrap();
    assert_eq!(
        check.objective.as_deref(),
        Some("Check the Create Order button")
    );
    assert!(check.execute);
    let runs = [
        run(2, "create order", None),
        run(3, "then create order using the ai assistant chat", None),
    ];
    let retry = resolve("try againg", &runs, None).unwrap();
    assert!(!retry.execute);
    assert_eq!(retry.previous_run.as_deref(), Some("run-3"));
    assert_eq!(
        local_response(&retry).unwrap()["compose"],
        "then create order using the ai assistant chat"
    );
    let strategy = resolve("use the AI assistant instead", &runs[..1], None).unwrap();
    assert_eq!(strategy.strategy, "target_assistant");
    assert!(strategy.objective.unwrap().ends_with("create order"));
    assert!(
        resolve("check that", &[], None)
            .unwrap()
            .objective
            .is_none()
    );
}

#[cfg(test)]
#[test]
fn working_memory_continuity_status_preflight_resume_and_guards() {
    let legacy_json = json!({
        "sequence": 1,
        "goal": "create inventory item",
        "run_id": "run-10",
        "control": null,
        "expected_route": null,
        "observed_route": null,
        "failed_assertion": null,
        "revision": null,
        "evidence_directory": null,
        "execution": {"mode": "web"}
    });
    let legacy_mem: WorkingMemory = serde_json::from_value(legacy_json).unwrap();
    assert!(legacy_mem.last_verdict.is_none());
    assert!(legacy_mem.blocker.is_none());
    assert!(!legacy_mem.preflight_blocked_only);

    let long_detail = format!(
        "Login required before creating inventory: {}",
        "x".repeat(400)
    );
    let preflight_wf = json!({
        "run_id": "run-11",
        "aggregate_status": "blocked",
        "steps": [{
            "status": "blocked",
            "checks": [{
                "kind": "preflight",
                "status": "blocked",
                "detail": long_detail
            }]
        }]
    });
    let preflight_mem = WorkingMemory::from_workflow(
        2,
        "check can create inventory item",
        &preflight_wf,
        &json!({"app_type": "web"}),
    );
    assert_eq!(preflight_mem.last_verdict.as_deref(), Some("blocked"));
    let blocker = preflight_mem.blocker.as_deref().unwrap();
    assert!(blocker.starts_with("Login required before creating inventory:"));
    assert!(blocker.len() <= 280);
    assert!(preflight_mem.preflight_blocked_only);

    for status_q in ["status", "where did we stop?", "what were we testing?"] {
        let res = resolve(status_q, &[], Some(&preflight_mem)).unwrap();
        assert!(!res.execute && !res.requires_review);
        let reply = local_response(&res).unwrap();
        let text = reply["text"].as_str().unwrap();
        assert!(text.contains("check can create inventory item"), "{reply}");
        assert!(text.contains("blocked"), "{reply}");
        assert!(reply.get("compose").is_none(), "{reply}");
    }

    for phrase in [
        "resume",
        "continue the test",
        "pick up where we left off",
        "use the provided test login and continue",
    ] {
        let res = resolve(phrase, &[], Some(&preflight_mem)).unwrap();
        assert!(res.execute, "expected auto-execute for '{phrase}'");
    }

    let mixed_wf = json!({
        "run_id": "run-12",
        "aggregate_status": "blocked",
        "steps": [
            {
                "status": "passed",
                "checks": [{"kind": "action", "status": "passed", "target_control": "Save"}]
            },
            {
                "status": "blocked",
                "checks": [{"kind": "preflight", "status": "blocked", "detail": "Session expired"}]
            }
        ]
    });
    let mixed_mem = WorkingMemory::from_workflow(
        3,
        "save inventory draft",
        &mixed_wf,
        &json!({"app_type": "web", "headless": true}),
    );
    assert!(!mixed_mem.preflight_blocked_only);

    for phrase in [
        "continue the test",
        "use the provided test login and continue",
        "retry it",
        "rerun the last check",
        "run it again",
    ] {
        let res = resolve(phrase, &[], Some(&mixed_mem)).unwrap();
        assert!(
            !res.execute && res.requires_review,
            "expected review for '{phrase}'"
        );
        let reply = local_response(&res).unwrap();
        assert_eq!(reply["objective"], res.objective.clone().unwrap());
        assert_eq!(reply["blocker"], "Session expired");
        assert!(reply["compose"].as_str().is_some());
        assert_eq!(
            reply["execution"],
            json!({"app_type": "web", "headless": true})
        );
    }

    for blocked_turn in [
        "can we resume the test?",
        "should we continue?",
        "don't continue",
        "do not retry",
        "hello there",
    ] {
        if let Some(res) = resolve(blocked_turn, &[], Some(&preflight_mem)) {
            assert!(!res.execute, "must never execute '{blocked_turn}'");
        }
    }
}

#[cfg(test)]
#[test]
fn explicit_retry_typo_executes_scoped_prior_workflow_and_respects_negations() {
    let scoped_turn = [Turn {
        id: 7,
        request: "check the login button is working or not".into(),
        progress: None,
        reply: Some(json!({
            "workflowRequest": "check the login button is working or not",
            "workflow": {
                "run_id": "run-7",
                "steps": [{"checks": [{"status": "blocked"}]}]
            }
        })),
    }];

    for phrase in ["chcke again", "chcek again", "check againg", "chcke againg"] {
        let res = resolve(phrase, &scoped_turn, None).unwrap();
        assert!(
            res.execute,
            "expected scoped retry execution for '{phrase}'"
        );
        assert!(!res.requires_review);
        assert_eq!(res.strategy, "retry");
        assert_eq!(res.previous_run.as_deref(), Some("run-7"));
        assert_eq!(
            res.objective.as_deref(),
            Some("check the login button is working or not")
        );
        assert!(local_response(&res).is_none());
    }

    for blocked in [
        "don't chcke again",
        "do not chcke again",
        "don't check again",
        "do not check again",
        "do not retry",
        "don't retry",
        "chcke again, don't run",
        "chcke again, do not execute",
        "without running, chcke again",
        "do not submit, chcke again",
        "chcke again?",
    ] {
        if let Some(res) = resolve(blocked, &scoped_turn, None) {
            assert!(
                !res.execute,
                "negation/question must not execute '{blocked}'"
            );
        }
    }

    let unscoped_turn = [Turn {
        id: 8,
        request: "create order".into(),
        progress: None,
        reply: Some(json!({
            "workflowRequest": "create order",
            "workflow": {
                "run_id": "run-8",
                "steps": [{"checks": [{"status": "passed"}]}]
            }
        })),
    }];
    let unscoped = resolve("chcke again", &unscoped_turn, None).unwrap();
    assert!(!unscoped.execute);
    assert!(unscoped.requires_review);
    assert_eq!(unscoped.strategy, "retry");

    let empty = resolve("chcke again", &[], None).unwrap();
    assert!(!empty.execute);
    assert!(empty.objective.is_none());
}

impl WorkingMemory {
    pub(super) fn from_workflow(
        sequence: u32,
        goal: &str,
        workflow: &Value,
        execution: &Value,
    ) -> Self {
        let checks = || {
            workflow["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|step| step["checks"].as_array().into_iter().flatten())
        };
        let matched = checks().find(|check| check["target_control"].is_string());
        let failed = checks().find(|check| check["status"] == "failed" && check["cleanup"] != true);
        let last_verdict = text(&workflow["verdict"])
            .or_else(|| text(&workflow["aggregate_status"]))
            .or_else(|| text(&workflow["status"]))
            .or_else(|| {
                let steps = workflow["steps"].as_array()?;
                if steps.iter().any(|step| step["status"] == "blocked") {
                    Some("blocked".to_owned())
                } else if steps.iter().any(|step| step["status"] == "failed") {
                    Some("failed".to_owned())
                } else if steps.iter().any(|step| step["status"] == "passed") {
                    Some("passed".to_owned())
                } else {
                    None
                }
            });
        let blocker = checks()
            .find(|check| {
                check["cleanup"] != true
                    && matches!(check["status"].as_str(), Some("blocked" | "failed"))
            })
            .and_then(|check| {
                text(&check["detail"])
                    .or_else(|| text(&check["summary"]))
                    .or_else(|| text(&check["reason"]))
                    .or_else(|| text(&check["title"]))
            })
            .or_else(|| {
                workflow["steps"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|step| {
                        step["kind"] != "cleanup"
                            && matches!(step["status"].as_str(), Some("blocked" | "failed"))
                    })
                    .and_then(|step| {
                        text(&step["detail"])
                            .or_else(|| text(&step["summary"]))
                            .or_else(|| text(&step["error"]))
                            .or_else(|| text(&step["title"]))
                    })
            })
            .map(|raw| bounded(&raw, 280));
        Self {
            sequence,
            goal: bounded(goal, 1200),
            run_id: text(&workflow["run_id"]),
            control: matched.and_then(|check| text(&check["target_control"])),
            expected_route: matched.and_then(|check| text(&check["expected_route"])),
            observed_route: matched.and_then(|check| text(&check["observed_route"])),
            failed_assertion: failed.and_then(|check| text(&check["title"])),
            last_verdict,
            blocker,
            preflight_blocked_only: is_proven_preflight_block(workflow),
            revision: text(&workflow["source_revision_at_start"]),
            evidence_directory: text(&workflow["directory"]),
            execution: execution.clone(),
        }
    }
}

fn is_proven_preflight_block(workflow: &Value) -> bool {
    let Some(steps) = workflow["steps"].as_array() else {
        return false;
    };
    if workflow["effects"]
        .as_array()
        .is_some_and(|effects| !effects.is_empty())
        || workflow["interactions"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    {
        return false;
    }
    let mut saw_preflight_blocked = false;
    for step in steps {
        if step["kind"] == "cleanup" {
            if step["status"] != "passed" {
                return false;
            }
            continue;
        }
        if matches!(step["status"].as_str(), Some("passed" | "failed"))
            || step["executed"] == true
            || step["effects"]
                .as_array()
                .is_some_and(|effects| !effects.is_empty())
        {
            return false;
        }
        if let Some(checks) = step["checks"].as_array() {
            for check in checks {
                if check["cleanup"] == true {
                    if check["status"] != "passed" {
                        return false;
                    }
                    continue;
                }
                let kind = check["kind"].as_str().unwrap_or_default();
                let status = check["status"].as_str().unwrap_or_default();
                if check["mutated"] == true
                    || check["executed"] == true
                    || check["target_control"].is_string()
                    || check["observed_route"].is_string()
                    || matches!(status, "passed" | "failed")
                {
                    return false;
                }
                if kind == "preflight" && status == "blocked" {
                    saw_preflight_blocked = true;
                } else {
                    return false;
                }
            }
        }
    }
    saw_preflight_blocked
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[derive(Serialize)]
pub(super) struct ResolvedRequest {
    pub(super) execute: bool,
    pub(super) previous_run: Option<String>,
    previous_turn: Option<u32>,
    objective: Option<String>,
    control: Option<String>,
    expected_route: Option<String>,
    last_verdict: Option<String>,
    blocker: Option<String>,
    strategy: &'static str,
    requires_review: bool,
    execution: Value,
}

pub(super) fn resolve(
    question: &str,
    turns: &[Turn],
    stored: Option<&WorkingMemory>,
) -> Option<ResolvedRequest> {
    let normalized = question.to_ascii_lowercase();
    let words: Vec<_> = normalized
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .skip_while(|word| ["ok", "okay", "then", "now", "please"].contains(word))
        .collect();
    let is_question = question.trim_end().ends_with('?');
    let forbids_exec = crate::agent::forbids_chat_execution(question);
    let status_query = matches!(
        words.as_slice(),
        ["status"]
            | ["what", "is", "the", "status"]
            | ["what", "s", "the", "status"]
            | ["current", "status"]
            | ["where", "did", "we", "stop"]
            | ["where", "did", "we", "leave", "off"]
            | ["where", "were", "we"]
            | ["what", "were", "we", "testing"]
            | ["what", "are", "we", "testing"]
            | ["what", "did", "we", "test"]
            | ["what", "was", "the", "last", "test" | "check"]
    );
    let again = |word: &str| word == "again" || near_word(word, "again");
    // Accept a misplaced letter in an otherwise explicit two-word retry.
    let check_verb = |word: &str| {
        near_word(word, "check")
            || (word.len() == 5 && word.starts_with("ch") && word.is_ascii() && {
                let mut letters = word.as_bytes().to_vec();
                letters.sort_unstable();
                let mut expected = *b"check";
                expected.sort_unstable();
                letters == expected
            })
    };
    let retry = matches!(
        words.as_slice(),
        ["try", word]
            | ["test" | "verify", word]
            | ["test" | "run" | "try", "it" | "that" | "this", word] if again(word)
    ) || matches!(
        words.as_slice(),
        [verb, word] if check_verb(verb) && again(word)
    ) || matches!(
        words.as_slice(),
        ["retest", "it" | "that" | "this"]
            | ["rerun", "it" | "that" | "this"]
            | ["retest"]
            | ["rerun"]
            | ["retry"]
            | ["retry", "it" | "that" | "this"]
            | ["check" | "test" | "run" | "verify", "now"]
            | [
                "check" | "test" | "run" | "verify",
                "it" | "that" | "this",
                "now"
            ]
            | [
                "retry",
                "the",
                "last" | "previous",
                "test" | "check" | "run"
            ]
            | ["run", "again"]
            | ["rerun", "the", "last", "test" | "check" | "run"]
    );
    let login_continue = matches!(
        words.as_slice(),
        [
            "use",
            "the",
            "provided",
            "test",
            "login",
            "and",
            "continue" | "resume"
        ] | [
            "use",
            "provided",
            "test",
            "login",
            "and",
            "continue" | "resume"
        ]
    );
    let continuation = login_continue
        || matches!(
            words.as_slice(),
            ["check" | "test" | "verify", "that" | "it" | "this"]
                | ["continue" | "resume"]
                | ["continue" | "resume", "testing" | "it" | "that" | "this"]
                | [
                    "continue" | "resume",
                    "the",
                    "test" | "check" | "run" | "qa"
                ]
                | ["pick", "up", "where", "we", "left", "off"]
        );
    let assistant = matches!(
        words.as_slice(),
        ["use", "the", "ai", "assistant", "instead"]
            | ["use", "the", "assistant", "instead"]
            | ["do", "it", "using", "the", "ai", "assistant"]
    );
    // A follow-on write is a new objective. Never grant it the previous run's approval.
    let action = words.iter().find(|word| {
        !matches!(
            **word,
            "any" | "anything" | "thing" | "and" | "just" | "please"
        )
    });
    let follow_on = matches!(
        action,
        Some(
            &("make"
                | "place"
                | "submit"
                | "create"
                | "save"
                | "send"
                | "confirm"
                | "book"
                | "complete")
        )
    ) && !forbids_exec
        && !is_question;
    if !status_query && !retry && !continuation && !assistant && !follow_on {
        return None;
    }
    let legacy = turns.iter().rev().find_map(|turn| {
        let reply = turn.reply.as_ref()?;
        reply["workflow"].is_object().then(|| {
            WorkingMemory::from_workflow(
                turn.id,
                reply["workflowRequest"].as_str().unwrap_or(&turn.request),
                &reply["workflow"],
                &reply["execution"],
            )
        })
    });
    let memory = match (stored, legacy.as_ref()) {
        (Some(saved), Some(recovered))
            if saved.sequence == recovered.sequence && saved.last_verdict.is_none() =>
        {
            Some(recovered)
        }
        _ => stored.or(legacy.as_ref()),
    };
    if follow_on {
        let prior = memory?;
        if question.trim() == prior.goal.trim() {
            return None;
        }
        let goal = prior.goal.to_ascii_lowercase();
        let subject = words
            .iter()
            .skip(1)
            .filter(|w| {
                !matches!(
                    **w,
                    "the"
                        | "my"
                        | "a"
                        | "an"
                        | "this"
                        | "that"
                        | "it"
                        | "now"
                        | "please"
                        | "form"
                        | "button"
                        | "using"
                        | "app"
                )
            })
            .collect::<Vec<_>>();
        let shared = subject.iter().any(|&&w| {
            w.len() >= 3
                && goal
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|part| part == w)
        });
        if !(shared || subject.is_empty() && words.contains(&"it")) {
            return None;
        }
    }
    let objective = memory.map(|memory| {
        if follow_on {
            format!("Test this next step in the selected application using approved synthetic data: {question}\nPrevious objective for context only: {}",memory.goal)
        } else if assistant {
            format!("Using the assistant embedded in the target application, perform this QA objective: {}", memory.goal)
        } else if login_continue {
            memory.goal.clone()
        } else if let Some(control) = memory.control.as_ref().filter(|_| continuation && targeted_control(&memory.goal)) {
            format!("Check the {control} button")
        } else {
            memory.goal.clone()
        }
    });
    let execute = !forbids_exec
        && !is_question
        && (continuation || retry)
        && memory.is_some_and(|memory| {
            memory.preflight_blocked_only
                || (((continuation && !login_continue) || retry)
                    && (targeted_control(&memory.goal)
                        || crate::universal_qa::login_button_only(&memory.goal)))
        });
    Some(ResolvedRequest {
        execute,
        previous_run: memory.and_then(|memory| memory.run_id.clone()),
        previous_turn: memory.map(|memory| memory.sequence),
        objective,
        control: memory.and_then(|memory| memory.control.clone()),
        expected_route: memory.and_then(|memory| memory.expected_route.clone()),
        last_verdict: memory.and_then(|memory| memory.last_verdict.clone()),
        blocker: memory.and_then(|memory| {
            memory
                .blocker
                .clone()
                .or_else(|| memory.failed_assertion.clone())
        }),
        strategy: if status_query {
            "status"
        } else if follow_on {
            "next_action"
        } else if assistant {
            "target_assistant"
        } else if retry {
            "retry"
        } else {
            "continue"
        },
        requires_review: !execute && !status_query && memory.is_some(),
        execution: memory
            .map(|memory| memory.execution.clone())
            .unwrap_or(Value::Null),
    })
}

pub(super) fn local_response(request: &ResolvedRequest) -> Option<Value> {
    if request.execute {
        return None;
    }
    let Some(objective) = &request.objective else {
        return Some(
            json!({"text":"This chat has no previous QA run to continue. Describe the feature you want to test."}),
        );
    };
    if request.strategy == "status" {
        let outcome = request.last_verdict.as_deref().unwrap_or("recorded");
        let text = match request.blocker.as_deref() {
            Some(blocker) => {
                format!("Last QA goal: {objective}. Outcome: {outcome}. Blocker: {blocker}")
            }
            None => format!("Last QA goal: {objective}. Outcome: {outcome}."),
        };
        return Some(json!({
            "text": text,
            "objective": objective,
            "last_verdict": request.last_verdict,
            "blocker": request.blocker,
            "previous_run": request.previous_run,
            "execution": request.execution,
        }));
    }
    let text = if request.strategy == "next_action" {
        "I’ve prepared the next step for the selected application. Review the scenario and any previous changes before sending it. No new action has run.".to_owned()
    } else if request.strategy == "target_assistant" {
        "I’ve kept the previous objective and prepared a new request for the target application’s assistant. Review the target and send the request to start a new run.".to_owned()
    } else if let Some(blocker) = request.blocker.as_deref() {
        format!(
            "I’ve restored the previous QA objective and settings. Prior blocker: {blocker}. Review the target and prior outcome before sending it again."
        )
    } else {
        "I’ve restored the previous QA objective and strategy. Review the target and prior outcome before sending it again. An earlier submission may already have taken effect.".to_owned()
    };
    Some(json!({
        "text": text,
        "objective": objective,
        "blocker": request.blocker,
        "last_verdict": request.last_verdict,
        "previous_run": request.previous_run,
        "control": request.control,
        "expected_route": request.expected_route,
        "compose": objective,
        "execution": request.execution,
    }))
}
