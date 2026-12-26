use super::{Turn, bounded};
use serde_json::{Value, json};
use std::fmt::Write;

#[derive(PartialEq, Eq)]
enum Intent {
    Diagnose,
    Report,
    Regression,
    Source,
    Screenshots,
    Network,
    Backend,
    Compare,
    Retest,
}

fn intent(question: &str) -> Option<Intent> {
    let lower = question.to_ascii_lowercase();
    let mut query = lower.trim().trim_end_matches(['?', '.', '!']);
    while let Some(rest) = ["please ", "can you ", "could you ", "now ", "then "]
        .iter()
        .find_map(|prefix| query.strip_prefix(prefix))
    {
        query = rest;
    }
    let words: Vec<_> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |word| words.contains(&word);
    let reference = [
        "it", "this", "that", "previous", "last", "same", "existing", "detected",
    ]
    .into_iter()
    .any(has);
    let subject = reference
        || ["issue", "failure", "defect", "bug", "error"]
            .into_iter()
            .any(has);
    let first = words.first().copied().unwrap_or_default();
    if matches!(
        query,
        "retest it"
            | "test it again"
            | "rerun it"
            | "rerun the last test"
            | "rerun the last check"
            | "repeat the same test"
    ) {
        return Some(Intent::Retest);
    }
    if has("compare")
        && reference
        && ["result", "test", "run", "previous"].into_iter().any(has)
        && !has("git")
    {
        return Some(Intent::Compare);
    }
    if ((has("jira") || (has("bug") && has("report")))
        && ["draft", "generate", "write", "create", "bug"]
            .into_iter()
            .any(has))
        || (has("developer")
            && ["explain", "tell", "summarize", "report", "write"]
                .into_iter()
                .any(has))
    {
        return Some(Intent::Report);
    }
    if first == "why"
        && ["fail", "failed", "failing", "broken", "rejected"]
            .into_iter()
            .any(has)
        || matches!(first, "how" | "fix" | "diagnose" | "investigate")
            && subject
            && ["fix", "diagnose", "investigate"].into_iter().any(has)
    {
        return Some(Intent::Diagnose);
    }
    if has("regression")
        && (has("tests") || has("cases"))
        && ["generate", "draft", "suggest", "write"]
            .into_iter()
            .any(has)
    {
        return Some(Intent::Regression);
    }
    if matches!(first, "show" | "open" | "view") && (has("screenshot") || has("screenshots")) {
        return Some(Intent::Screenshots);
    }
    if (reference
        || ["api", "ipc", "network", "request", "latency", "timings"]
            .into_iter()
            .any(has))
        && ["slow", "timing", "timings", "latency", "performance"]
            .into_iter()
            .any(has)
        && matches!(first, "is" | "which" | "show" | "what" | "how" | "was")
    {
        return Some(Intent::Network);
    }
    if (has("backend") || has("logs")) && matches!(first, "show" | "what" | "did") {
        return Some(Intent::Backend);
    }
    if matches!(
        query,
        "show the code" | "show me the code" | "show the source" | "which files need changing"
    ) || subject
        && matches!(first, "which" | "where" | "show")
        && ["files", "function", "functions", "code", "source"]
            .into_iter()
            .any(has)
    {
        return Some(Intent::Source);
    }
    None
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn field<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

fn problem(check: &Value) -> bool {
    matches!(
        field(check, "status"),
        "failed" | "error" | "blocked" | "incomplete" | "inconclusive" | "cancelled"
    ) && check["cleanup"].as_bool() != Some(true)
        && check["kind"] != "supporting"
}

fn observations(workflow: &Value) -> Vec<&Value> {
    items(&workflow["steps"])
        .flat_map(|step| {
            let checks: Vec<_> = items(&step["checks"]).collect();
            if checks.is_empty() {
                vec![step]
            } else {
                checks
            }
        })
        .collect()
}

pub(super) fn answer(question: &str, workspace: Option<&str>, turns: &[Turn]) -> Option<Value> {
    let intent = intent(question)?;
    let mut runs: Vec<_> = turns
        .iter()
        .rev()
        .filter_map(|turn| {
            let reply = turn.reply.as_ref()?;
            reply["workflow"]
                .is_object()
                .then_some((turn, reply, &reply["workflow"]))
        })
        .collect();
    if !matches!(intent, Intent::Compare | Intent::Retest) && runs.len() > 1 {
        let query = question.to_ascii_lowercase();
        let terms: Vec<_> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|term| {
                term.len() >= 4
                    && ![
                        "test",
                        "check",
                        "that",
                        "this",
                        "previous",
                        "last",
                        "show",
                        "which",
                        "what",
                        "developer",
                        "explain",
                        "failed",
                        "fail",
                        "failing",
                        "code",
                        "backend",
                    ]
                    .contains(term)
            })
            .collect();
        runs.sort_by_cached_key(|(turn, reply, _)| {
            let goal = reply["workflowRequest"]
                .as_str()
                .unwrap_or(&turn.request)
                .to_ascii_lowercase();
            let words: Vec<_> = goal.split(|c: char| !c.is_alphanumeric()).collect();
            std::cmp::Reverse(terms.iter().filter(|term| words.contains(term)).count())
        });
    }
    let mut runs = runs.into_iter();
    let Some((turn, reply, workflow)) = runs.next() else {
        let text = if turns.is_empty()
            && matches!(
                intent,
                Intent::Diagnose | Intent::Report | Intent::Source | Intent::Regression
            ) {
            return None;
        } else {
            "This conversation has no recorded QA run for that follow-up. Open the conversation that contains the run, or describe the issue you want to investigate."
        };
        return Some(json!({"text": text}));
    };
    let goal = reply["workflowRequest"].as_str().unwrap_or(&turn.request);
    let report = field(workflow, "directory");
    let code = workflow["code"]
        .as_array()
        .or_else(|| reply["code"].as_array());
    let checks = observations(workflow);
    let problems: Vec<_> = checks
        .iter()
        .copied()
        .filter(|check| problem(check))
        .take(10)
        .collect();
    let code_evidence = || {
        if let Some(code) = code.filter(|code| !code.is_empty()) {
            return json!(code);
        }
        // Inspect current source only when the historical run has no code. Label it separately below.
        workspace
            .and_then(|id| {
                let progress = crate::run_progress::RunProgress::default();
                crate::workspace::explain_project(id, goal, &[], &progress)
                    .ok()
                    .and_then(|result| {
                        serde_json::to_value(
                            result.functions.into_iter().take(4).collect::<Vec<_>>(),
                        )
                        .ok()
                    })
            })
            .unwrap_or_else(|| json!([]))
    };
    Some(match intent {
        Intent::Retest => json!({
            "text": if reply["execution"].is_object() {
                "I’ve restored the previous QA request and its target settings. Review them and submit it to start a new run."
            } else {
                "I’ve restored the previous QA request. The original target settings were unavailable. Check the target before submitting."
            },
            "compose": goal,
            "execution": reply["execution"],
        }),
        Intent::Screenshots => {
            if reply["legacyEvidence"].as_bool() == Some(true) {
                return Some(
                    json!({"text": "The imported conversation did not bind its screenshot files to this run. Open the original QA report to inspect its evidence."}),
                );
            }
            let mut paths: Vec<_> = items(&workflow["steps"])
                .flat_map(|step| items(&step["artifacts"]))
                .filter_map(Value::as_str)
                .filter(|path| path.to_ascii_lowercase().ends_with(".png"))
                .collect();
            paths.sort_unstable();
            paths.dedup();
            let images: Vec<_> = paths
                .into_iter()
                .take(6)
                .filter_map(|path| {
                    let data = crate::qa_workflow::load_screenshot(path)?;
                    let name = std::path::Path::new(path).file_name()?.to_string_lossy();
                    Some(json!([name, data]))
                })
                .collect();
            json!({"text": if images.is_empty() { "Screenshot evidence for this run is unavailable." } else { "Screenshots from the previous check." }, "images":images})
        }
        Intent::Source => {
            let evidence = code_evidence();
            let text = if evidence.as_array().is_none_or(Vec::is_empty) {
                "I couldn’t resolve source for the previous run."
            } else if code.is_some_and(|code| !code.is_empty()) {
                "Here is the source evidence from the previous check."
            } else {
                "These source matches come from the current workspace. The earlier run did not retain its source excerpts."
            };
            json!({"text": text, "code": evidence})
        }
        Intent::Network => {
            let mut timings: Vec<_> = items(&workflow["network_lab"]["timings"])
                .filter(|row| row["max_ms"].as_f64().is_some())
                .collect();
            timings.sort_by(|a, b| {
                b["max_ms"]
                    .as_f64()
                    .unwrap_or_default()
                    .total_cmp(&a["max_ms"].as_f64().unwrap_or_default())
            });
            let mut findings: Vec<_> = timings
                .into_iter()
                .take(8)
                .map(|row| {
                    format!(
                        "**{} {}** · {} · {} samples · median {:.1} ms · maximum {:.1} ms",
                        field(row, "method"),
                        field(row, "url"),
                        field(row, "transport"),
                        row["count"],
                        row["median_ms"].as_f64().unwrap_or_default(),
                        row["max_ms"].as_f64().unwrap_or_default()
                    )
                })
                .collect();
            findings.extend(
                items(&workflow["network_lab"]["ipc_probes"])
                    .take(6)
                    .map(|probe| {
                        format!(
                            "IPC {} · {} ms · application success {} · timeout {}",
                            field(probe, "operation"),
                            probe["round_trip_ms"],
                            probe["application_success"],
                            probe["timed_out"]
                        )
                    }),
            );
            json!({"text": if findings.is_empty() { "The previous run did not record completed request timings." } else { "These are the longest recorded operations in the previous run. The report contains no performance requirement to compare them against." }, "findings":findings})
        }
        Intent::Backend => {
            let mut findings: Vec<_> = items(&workflow["backend_logs"]["incident_groups"])
                .take(8)
                .map(|incident| {
                    format!(
                        "{} · {}",
                        field(incident, "severity"),
                        field(incident, "sample_message")
                    )
                })
                .collect();
            findings.extend(
                items(&workflow["network_lab"]["ipc_probes"])
                    .filter(|probe| probe["application_success"].as_bool() == Some(false))
                    .take(6)
                    .map(|probe| {
                        format!(
                            "Application rejection in IPC operation {}",
                            field(probe, "operation")
                        )
                    }),
            );
            json!({"text": if findings.is_empty() { "The saved run contains no matching backend incident or structured rejection. The captured data may not cover the failing operation." } else { "The previous run recorded these backend observations." }, "findings":findings})
        }
        Intent::Compare => {
            let Some((older, older_reply, older_workflow)) = runs.next() else {
                return Some(json!({"text":"This conversation has only one QA run to compare."}));
            };
            json!({"text": "Here are the two most recent recorded runs. Compare assertions with the same verified scope.",
                "findings": [format!("Latest · {} · {} · {}", goal, field(reply, "text"), report),
                format!("Earlier · {} · {} · {}", older_reply["workflowRequest"].as_str().unwrap_or(&older.request), field(older_reply, "text"), field(older_workflow,"directory"))]})
        }
        Intent::Regression => {
            let drafts: Vec<_> = items(&workflow["draft_cases"])
                .take(6)
                .map(|case| {
                    format!(
                        "**{}** · Expected: {}",
                        field(case, "title"),
                        field(case, "expected")
                    )
                })
                .collect();
            let mut findings: Vec<_> = problems.iter().map(|check| format!(
                "**{}** · Reproduce the recorded conditions, then assert the required outcome with an independent check.",
                field(check, "title")
            )).collect();
            findings.extend(drafts);
            json!({"text": if findings.is_empty() { "The previous run contains no failed assertions or source-backed draft cases to turn into a focused regression." } else { "Regression test drafts for the previous run. These cases require execution." }, "findings": findings})
        }
        Intent::Diagnose | Intent::Report => {
            let confirmed = problems
                .iter()
                .find(|check| field(check, "status") == "failed");
            let title = confirmed
                .or_else(|| problems.first())
                .map(|check| field(check, "title"));
            let mut text = match title {
                Some(title) if confirmed.is_some() => format!("**Failed assertion — {title}**"),
                Some(title) => format!("**Investigation needed — {title}**"),
                None => "The previous run recorded no failed assertion for this request.".into(),
            };
            let _ = write!(
                text,
                "\n\n**Tested request**\n\n{}\n\n**Recorded result**\n\n{}",
                bounded(goal, 1_200),
                bounded(field(reply, "text"), 1_200)
            );
            let revision = field(workflow, "source_revision_at_start");
            if !revision.is_empty() {
                let _ = write!(
                    text,
                    "\n\nSource HEAD at run start: `{}`.",
                    bounded(revision, 64)
                );
            }
            if !problems.is_empty() {
                let _ = write!(text, "\n\n**Actual behavior**\n");
                for check in &problems {
                    let detail = check["detail"]
                        .as_str()
                        .unwrap_or_else(|| field(check, "summary"));
                    let _ = writeln!(
                        text,
                        "- **{}** · {} · {}",
                        field(check, "title"),
                        field(check, "status"),
                        bounded(detail, 750)
                    );
                }
                let recommendation = confirmed
                    .and_then(|check| check["detail"].as_str())
                    .map(str::to_ascii_lowercase);
                let suggestion = match recommendation.as_deref() {
                    Some(detail)
                        if detail.contains("required")
                            && (detail.contains("missing") || detail.contains("omit")) =>
                    {
                        "Compare the submitted payload with the backend’s required fields. Trace each missing field to the form state and request builder. Add a regression that submits valid data through the UI, checks the application result and independently verifies persistence."
                    }
                    Some(detail) if detail.contains("obstruct") => {
                        "Check the target’s overlay and focus state at the recorded click. Verify normal pointer interaction after the expected overlay transition."
                    }
                    Some(detail)
                        if detail.contains("rejected") || detail.contains("validation") =>
                    {
                        "Trace frontend request construction and backend validation using the recorded rejection. Verify both the valid-input result and the error shown for invalid input."
                    }
                    _ => {
                        "Use the failed expectation and linked source to trace the first state transition that differs from the expected behavior. Reproduce it on an isolated target and add an independent assertion at that boundary."
                    }
                };
                let _ = write!(text, "\n**Recommended next step**\n\n{suggestion}");
                if confirmed.is_none() {
                    let _ = write!(
                        text,
                        " Resolve the recorded blocker or evidence gap before assigning an application defect."
                    );
                }
            }
            if !report.is_empty() {
                let _ = write!(text, "\n\n**Saved report**\n\n`{report}`");
            }
            if intent == Intent::Report {
                let _ = write!(
                    text,
                    "\n\n**Reproduction and expected behavior**\n\nUse the approved target and follow the recorded action sequence in the saved report."
                );
                for case in items(&workflow["page"]["cases"])
                    .filter(|case| case["status"] == "failed")
                    .take(5)
                {
                    let _ = write!(
                        text,
                        "\n\n- **{}** · Expected: {} · Observed: {}",
                        field(case, "title"),
                        bounded(field(case, "expected"), 550),
                        bounded(field(case, "observed"), 550)
                    );
                }
                let _ = write!(
                    text,
                    "\n\n**Regression**\n\nRepeat the affected workflow and verify the original expectation independently."
                );
            }
            let rules: Vec<_> = items(&workflow["graph_summary"]["blast_radius"]["ba_rules"])
                .filter_map(Value::as_str)
                .take(4)
                .collect();
            if !rules.is_empty() {
                let _ = writeln!(text, "\n\n**Relevant business-rule candidates**\n");
                for rule in rules {
                    let _ = writeln!(text, "- {}", bounded(rule, 350));
                }
            }
            let _ = write!(
                text,
                "\n\n**Evidence limits**\n\nThe assertion outcomes describe the recorded behavior. The failing layer and exact code change require supporting runtime and source evidence."
            );
            json!({"text": text, "code": code_evidence()})
        }
    })
}
