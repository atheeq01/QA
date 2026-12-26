//! Plans a selected-project QA turn and executes only registered QA MCP tools.
use crate::{mcp_tools, run_progress::RunProgress};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt::Write;

pub mod analyst;
pub mod approval;
pub mod brain;
pub mod capabilities;
pub mod config;
pub mod durable;
mod evidence;
pub mod evidence_bundle;
pub mod failure_analyst;
pub mod observability_node;
mod planning;
pub mod readiness;
mod report;
mod requirements;
pub mod router;
pub mod verifier;

use evidence::StepEvidence;
use planning::{draft_cases, history_summary, plan_with_context};

pub(crate) fn requests_conversation(prompt: &str) -> bool {
    let words: Vec<String> = prompt
        .to_ascii_lowercase()
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect();
    if words.iter().any(|word| {
        matches!(
            word.as_str(),
            "chatbot" | "assistant" | "assitent" | "asistant" | "assitant" | "chat" | "copilot"
        )
    }) {
        return true;
    }
    words.iter().any(|w| w == "ai")
        && words.iter().any(|w| {
            matches!(
                w.as_str(),
                "working"
                    | "work"
                    | "reply"
                    | "respond"
                    | "responding"
                    | "alive"
                    | "order"
                    | "inventory"
            )
        })
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    AnalyzeAndDraft,
    Explain,
    CodeQuality,
    CompareGit,
    CheckPage,
    ReplayFixture,
    VerifySelectedRuntime,
}

impl Step {
    fn title(self) -> &'static str {
        match self {
            Self::AnalyzeAndDraft => "Analyze project source and draft test cases",
            Self::Explain => "Explain selected-project source",
            Self::CodeQuality => "Review selected-project code quality",
            Self::CompareGit => "Compare the selected Git revisions",
            Self::CheckPage => "Inspect the supplied local page",
            Self::ReplayFixture => "Run the approved synthetic WEB-FORM-001 replay",
            Self::VerifySelectedRuntime => "Verify the requested behavior on the selected app",
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QaTurnContext {
    pub prompt: String,
    #[serde(default)]
    pub verdict: String,
    #[serde(default)]
    pub response: String,
    #[serde(default)]
    pub blocker: Option<String>,
    #[serde(default)]
    pub focus: Vec<crate::workspace::SourceFocus>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QaRequest {
    pub workspace_id: String,
    pub prompt: String,
    pub web: Option<Value>,
    pub base: Option<String>,
    pub head: Option<String>,
    #[serde(default)]
    pub history: Vec<QaTurnContext>,
}

#[derive(Serialize)]
pub struct QaStepResult {
    title: &'static str,
    tool: Option<&'static str>,
    status: &'static str,
    summary: String,
    artifacts: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    checks: Vec<RuntimeCheck>,
}

#[derive(Serialize)]
struct RuntimeCheck {
    title: String,
    status: String,
    detail: String,
    cleanup: bool,
    kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_control: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_route: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_route: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    assertion: Option<Value>,
}

#[derive(Serialize)]
pub struct QaWorkflow {
    planner: String,
    steps: Vec<QaStepResult>,
    directory: String,
    run_id: String,
    graph_snapshot: Option<String>,
    code: Option<Value>,
    page: Option<Value>,
    screenshot: Option<String>,
    captures: Vec<(String, String)>,
    draft_cases: Option<Value>,
    graph_summary: Option<Value>,
    backend_logs: Option<Value>,
    network_lab: Option<Value>,
    console_issues: Option<Value>,
    pub source_revision_at_start: Option<String>,
    pub verdict: evidence_bundle::ExecutionVerdict,
    pub verdict_reason: Option<String>,
    pub tool_decisions: Vec<config::ToolDecisionLog>,
    pub capabilities: readiness::TargetCapabilities,
}

type WorkflowTool = fn(&str, &Value, &RunProgress) -> Result<Value, String>;

struct WorkflowServices {
    request_model: planning::PlannerRequest,
    call_tool: WorkflowTool,
}

/// Shared unified QA agent graph entry point for CLI chat, Studio chat, and Project QA.
pub fn run_shared_qa(
    workspace_id: &str,
    prompt: &str,
    web: Option<Value>,
    progress: &RunProgress,
) -> Result<QaWorkflow, String> {
    run(
        QaRequest {
            workspace_id: workspace_id.to_owned(),
            prompt: prompt.to_owned(),
            web,
            base: None,
            head: None,
            history: Vec::new(),
        },
        progress,
    )
}

pub fn run(req: QaRequest, progress: &RunProgress) -> Result<QaWorkflow, String> {
    run_with_services(
        req,
        progress,
        WorkflowServices {
            request_model: crate::workspace::gemini_qa_request,
            call_tool: |name, arguments, progress| {
                mcp_tools::call_tool_with_progress(
                    mcp_tools::McpGroup::Full,
                    mcp_tools::McpScope::Qa,
                    name,
                    arguments,
                    progress,
                )
                .map_err(|(_, error)| error)
            },
        },
    )
}

/// Loads a bounded PNG from the owned visual evidence directory.
pub fn load_screenshot(path: &str) -> Option<String> {
    evidence::screenshot_data(path)
}

fn run_with_services(
    req: QaRequest,
    progress: &RunProgress,
    services: WorkflowServices,
) -> Result<QaWorkflow, String> {
    let started = std::time::Instant::now();
    let adaptive_browser = crate::universal_qa::uses_browser_agent(req.web.as_ref());
    let graph_config = config::GraphConfig::for_run(adaptive_browser);
    progress.limit_runtime(crate::dynamic_runner::runtime_limit().min(graph_config.max_duration()));
    crate::studio_log::log(
        "WORKFLOW",
        format!(
            "start workspace={} prompt={}",
            req.workspace_id,
            crate::studio_log::summarize_text(&req.prompt, 160)
        ),
    );
    let root = crate::workspace::resolve_registered(&req.workspace_id)?;
    let source_revision_at_start =
        crate::gitops::func_diff::resolve_commit_oid_local(&root, "HEAD")
            .ok()
            .map(|id| id.as_str().to_owned());
    if req.prompt.trim().is_empty() || req.prompt.len() > 1_200 {
        return Err("Enter a QA request of 1,200 bytes or fewer.".into());
    }
    progress.set_qa_model_budget(if adaptive_browser {
        crate::universal_qa::browser_agent_model_budget()
    } else if crate::dynamic_runner::targeted_control(&req.prompt) {
        10
    } else {
        48
    });
    let (history_focus, history_hints, history_text) = history_summary(&req);
    progress.phase(Step::AnalyzeAndDraft.title())?;
    let mut steps = Vec::new();
    let mut records = Vec::new();
    let mut evidence = StepEvidence::default();
    let mut cases = None;
    let mut source_prepared = false;
    let mut inventory_evidence = None;
    let mut graph_summary: Option<Value> = None;
    let mut graph_snapshot = None;
    let mut qa_brief = String::new();

    let mut analysis_step = QaStepResult {
        title: Step::AnalyzeAndDraft.title(),
        tool: Some("project_plan_cases"),
        status: "blocked",
        summary: String::new(),
        artifacts: Vec::new(),
        checks: Vec::new(),
    };
    let analysis_args = json!({
        "workspace_id": req.workspace_id,
        "question": req.prompt,
        "browser_only": adaptive_browser,
        "focus": history_focus,
        "history_hints": history_hints,
    });
    let mut tool_decisions: Vec<config::ToolDecisionLog> = Vec::new();
    let approval_scope = approval::RunApprovalScope::new(
        req.web
            .as_ref()
            .and_then(|w| w.get("url").and_then(Value::as_str)),
        true,
        req.web
            .as_ref()
            .and_then(|w| w.get("allow_writes").and_then(Value::as_bool))
            == Some(true),
        [
            "project_plan_cases",
            "project_explain_source",
            "project_review_source",
            "project_compare_revisions",
            "project_review_page",
            "project_run_universal_qa",
            "approved_web_replay",
        ]
        .into_iter()
        .map(str::to_owned),
    )?;
    let mut shortlisted_cases = Vec::new();
    let _ = approval_scope.validate_tool_call("project_plan_cases", None, false);
    match (services.call_tool)("project_plan_cases", &analysis_args, progress) {
        Err(error) => {
            tool_decisions.push(config::ToolDecisionLog::record(
                "Analyst",
                "project_plan_cases",
                "Index project source and draft initial test cases",
                "workflow_start",
                true,
                "error",
            ));
            analysis_step.summary = error;
        }
        Ok(output) => {
            tool_decisions.push(config::ToolDecisionLog::record(
                "Analyst",
                "project_plan_cases",
                "Index project source and draft initial test cases",
                "workflow_start",
                true,
                "completed",
            ));
            progress.check()?;
            analysis_step.status = "completed";
            let shortlisted = output["cases"].as_array().map_or(0, Vec::len);
            analysis_step.summary = if adaptive_browser {
                let routes = output["graph_summary"]["routes"]
                    .as_array()
                    .map_or(0, Vec::len);
                format!(
                    "Indexed {} files across {} project areas. Found {routes} browser routes and {} matching UI declarations for comparison with live controls.",
                    output["graph_summary"]["files"].as_u64().unwrap_or(0),
                    output["areas"],
                    output["graph_summary"]["source_matches"]
                        .as_u64()
                        .unwrap_or(0)
                )
            } else {
                format!(
                    "Indexed {} project areas and {} workflow declarations. Selected {shortlisted} of {} source-backed draft cases for this request.",
                    output["areas"], output["surfaces"], output["total_draft_cases"]
                )
            };
            if let Some(dir) = output["analysis_directory"].as_str() {
                graph_snapshot = Some(format!("{dir}/knowledge-graph.json"));
                analysis_step.artifacts.extend(
                    [
                        "PROJECT-STRUCTURE.md",
                        "file-structure.json",
                        "function-graph.json",
                        "knowledge-graph.json",
                        "test-cases.json",
                    ]
                    .map(|file| format!("{dir}/{file}")),
                );
            }
            evidence.code = output
                .get("functions")
                .filter(|value| !value.is_null())
                .cloned();
            shortlisted_cases = output["cases"].as_array().cloned().unwrap_or_default();
            source_prepared = true;
            inventory_evidence = output["inventory_evidence"].as_str().map(str::to_owned);
            graph_summary = output
                .get("graph_summary")
                .cloned()
                .filter(|v| !v.is_null());
            if let Some(graph) = &graph_summary
                && let Some(note) = format_skipped_coverage_summary(
                    graph["skipped_paths"].as_u64().unwrap_or_default() as usize,
                    graph["parse_errors"].as_u64().unwrap_or_default() as usize,
                    graph["unsupported_files"].as_u64().unwrap_or_default() as usize,
                )
            {
                let _ = write!(analysis_step.summary, " {note}");
            }
            qa_brief = output["qa_brief"].as_str().unwrap_or_default().to_owned();
            records.push(json!({"tool":"project_plan_cases","result":output}));
        }
    }

    let requested_url = req
        .web
        .as_ref()
        .and_then(|web| web["url"].as_str())
        .map(str::trim)
        .filter(|url| !url.is_empty());
    let capabilities = readiness::assess_run_capabilities(&req.workspace_id, &root, requested_url);
    let router_decision =
        router::route_request(&req, &capabilities, progress, services.request_model).ok();
    if let Some(decision) = &router_decision {
        records.push(json!({"tool": "router", "result": decision}));
        let (analyst_records, analyst_decisions) = analyst::run(
            &decision.needs_analyst_tools,
            &req.workspace_id,
            &req.prompt,
            req.base.as_deref(),
            req.head.as_deref(),
            progress,
        );
        records.extend(analyst_records);
        tool_decisions.extend(analyst_decisions);
    }
    crate::studio_log::log(
        "WORKFLOW",
        format!(
            "capabilities web={} desktop={} api={} db={} runners={} missing={} router={:?}",
            capabilities.web.supported,
            capabilities.desktop.supported,
            capabilities.backend_api.supported,
            capabilities.database.supported,
            capabilities.existing_tests.runners.len(),
            capabilities.missing_environment.len(),
            router_decision.as_ref().map(|r| r.execution_mode)
        ),
    );
    let requirement_context = {
        let requirements = requirements::collect(&req.workspace_id, &req.prompt, progress)?;
        let _ = write!(analysis_step.summary, " {}", requirements.summary);
        requirements.context
    };
    let draft_requested = !adaptive_browser
        && crate::agent::chat_intent(&req.prompt) == crate::agent::ChatIntent::ReportDraft;
    let execution_allowed = adaptive_browser
        || (!draft_requested && !crate::agent::forbids_chat_execution(&req.prompt));
    let local_check = if adaptive_browser || !execution_allowed {
        None
    } else if crate::universal_qa::crawl_request(&req.prompt) {
        Some((
            "Local page discovery",
            "page_crawl",
            "Check static routes from the graph and visible local links without submitting forms.",
        ))
    } else if crate::universal_qa::registration_request(&req.prompt) {
        Some((
            "Local registration check",
            "dynamic_scenario",
            "Find the registration page or tab and verify its form without creating a user.",
        ))
    } else if crate::universal_qa::login_request(&req.prompt) {
        Some((
            "Local login verification",
            "dynamic_scenario",
            "Inspect the selected application's sign-in form and verify the resulting session.",
        ))
    } else {
        None
    };
    let openapi_context = if !adaptive_browser
        && local_check.is_none()
        && req.prompt.contains('/')
        && crate::workspace::qa_context_allowed(progress, "qa_source")
    {
        planning::openapi_planning_context(&root, &req.prompt)
    } else {
        String::new()
    };
    // Put matched requirements ahead of the tail of the source context.
    let mut planning_brief = format!("{requirement_context}{openapi_context}{qa_brief}");
    if local_check.is_none() && planning_brief.len() > 4800 {
        planning_brief.truncate(planning_brief.floor_char_boundary(4800));
        planning_brief.push_str("\n[Partial project context]");
        analysis_step
            .summary
            .push_str(" Planner context truncated at 4800 bytes.");
    }
    let repository_run =
        execution_allowed && req.web.is_none() && crate::repo_tests::requested(&req.prompt);
    let schema_run = execution_allowed
        && req.web.is_none()
        && crate::universal_qa::sqlite_schema_request(&req.prompt).is_some();
    let desktop_block = if adaptive_browser || !execution_allowed || schema_run || repository_run {
        None
    } else {
        desktop_preflight_block(&req, &root)
    };
    let (planner, plan, routing) = if adaptive_browser {
        (
            "Adaptive browser agent".into(),
            vec![Step::AnalyzeAndDraft, Step::VerifySelectedRuntime],
            planning::RuntimeRouting {
                intent: "browser_agent".into(),
                run_ui: true,
                run_backend_mcp: false,
                scan_backend_logs: false,
                rationale: "Discover the web entry point and verify browser actions against fresh DOM evidence.".into(),
            },
        )
    } else if draft_requested {
        (
            "Project case draft".into(),
            vec![Step::AnalyzeAndDraft],
            planning::RuntimeRouting {
                intent: "case_draft".into(),
                run_ui: false,
                run_backend_mcp: false,
                scan_backend_logs: false,
                rationale: "Generate test cases from the selected project without executing them."
                    .into(),
            },
        )
    } else if schema_run {
        (
            "SQLite schema check".into(),
            vec![Step::AnalyzeAndDraft, Step::VerifySelectedRuntime],
            planning::RuntimeRouting {
                intent: "sqlite_schema".into(),
                run_ui: false,
                run_backend_mcp: false,
                scan_backend_logs: false,
                rationale: "Inspect the configured SQLite schema in read-only mode.".into(),
            },
        )
    } else if repository_run {
        let routing = planning::RuntimeRouting {
            intent: "repository_tests".into(),
            run_ui: false,
            run_backend_mcp: crate::repo_tests::mcp_request(&req.prompt),
            scan_backend_logs: false,
            rationale:
                "Run the selected local test harness or MCP protocol check in the Windows sandbox."
                    .into(),
        };
        (
            "Repository test runner".into(),
            vec![Step::AnalyzeAndDraft, Step::VerifySelectedRuntime],
            routing,
        )
    } else if desktop_block.is_some() {
        (
            "Desktop preflight check".into(),
            vec![Step::AnalyzeAndDraft, Step::VerifySelectedRuntime],
            planning::RuntimeRouting {
                intent: "desktop_preflight".into(),
                run_ui: true,
                run_backend_mcp: false,
                scan_backend_logs: false,
                rationale: "Blocked at desktop preflight before invoking the AI planner.".into(),
            },
        )
    } else if let Some((name, intent, rationale)) = local_check {
        (
            name.into(),
            vec![Step::AnalyzeAndDraft, Step::VerifySelectedRuntime],
            planning::RuntimeRouting {
                intent: intent.into(),
                run_ui: true,
                run_backend_mcp: false,
                scan_backend_logs: false,
                rationale: rationale.into(),
            },
        )
    } else {
        plan_with_context(
            &req,
            &planning_brief,
            &history_text,
            &history_hints,
            progress,
            services.request_model,
        )?
    };
    crate::studio_log::log(
        "WORKFLOW",
        format!(
            "routing planner={} intent={} ui={} backend_mcp={} backend_logs={} rationale={}",
            planner,
            routing.intent,
            routing.run_ui,
            routing.run_backend_mcp,
            routing.scan_backend_logs,
            crate::studio_log::summarize_text(&routing.rationale, 140)
        ),
    );
    let conversation = !adaptive_browser
        && (requests_conversation(&req.prompt)
            || matches!(routing.intent.as_str(), "chat_order" | "chat_inventory"));
    let title = |step: Step| {
        if schema_run && step == Step::VerifySelectedRuntime {
            "Verify the requested SQLite schema"
        } else if repository_run && step == Step::VerifySelectedRuntime {
            if routing.run_backend_mcp {
                "Inspect MCP declarations and configured servers"
            } else {
                "Execute discovered repository tests"
            }
        } else if conversation && step == Step::VerifySelectedRuntime {
            "Verify the requested behavior through the chat interface"
        } else {
            step.title()
        }
    };
    progress.set_plan(plan.iter().copied().map(title).collect())?;

    if source_prepared && draft_requested {
        match draft_cases(
            &req,
            &planning_brief,
            &history_text,
            progress,
            services.request_model,
        ) {
            Ok(mut drafts) => {
                let local = drafts
                    .iter()
                    .filter(|case| case.get("technique").is_some())
                    .count();
                let _ = write!(
                    analysis_step.summary,
                    " Drafted {} test cases from indexed requirements and {} through the AI planner.",
                    local,
                    drafts.len() - local,
                );
                drafts.append(&mut shortlisted_cases);
                shortlisted_cases = drafts;
            }
            Err(err) => {
                let reason: String = crate::ai::scrub_secret(&err, None)
                    .chars()
                    .take(140)
                    .collect();
                let _ = write!(
                    analysis_step.summary,
                    " AI case drafts were unavailable for this run ({reason})."
                );
            }
        }
        progress.check()?;
        if conversation && let Some(line) = &inventory_evidence {
            let _ = write!(
                analysis_step.summary,
                "\nBA evidence {}",
                line.trim_start_matches("- ")
            );
        }
        cases = Some(Value::Array(shortlisted_cases));
    } else if source_prepared && !repository_run && !plan.contains(&Step::VerifySelectedRuntime) {
        cases = Some(Value::Array(shortlisted_cases));
    }
    if let Some(note) = format_missing_environment_summary(
        &capabilities.missing_environment,
        &req,
        &routing,
        schema_run,
    ) {
        let _ = write!(analysis_step.summary, " {note}");
    }
    if let Some(summary) = graph_summary.as_mut().and_then(Value::as_object_mut) {
        summary.insert("routing_intent".into(), json!(routing.intent));
        summary.insert("routing_rationale".into(), json!(routing.rationale));
        summary.insert("run_ui".into(), json!(routing.run_ui));
        summary.insert("run_backend_mcp".into(), json!(routing.run_backend_mcp));
        summary.insert("scan_backend_logs".into(), json!(routing.scan_backend_logs));
    }
    steps.push(analysis_step);

    // The browser request identifies a workspace and URL, not an owned runtime
    // run_id. Never attach the global latest process to this project's report.
    // The adaptive runner still scans its own output and configured project logs.
    let obs_guard = observability_node::ObservabilityGuard::start(
        !adaptive_browser
            && router_decision
                .as_ref()
                .is_some_and(|r| r.needs_observability),
        &req.workspace_id,
        progress,
    );

    let mut replans_used = 0usize;
    let mut pending_steps: Vec<Step> = plan
        .into_iter()
        .filter(|s| *s != Step::AnalyzeAndDraft)
        .collect();
    let mut idx = 0usize;
    while idx < pending_steps.len() {
        let step = pending_steps[idx];
        idx += 1;
        let mut result = QaStepResult {
            title: title(step),
            tool: None,
            status: "blocked",
            summary: String::new(),
            artifacts: Vec::new(),
            checks: Vec::new(),
        };
        if let Err(error) = progress.phase(title(step)) {
            result.status = if progress.is_cancelled() {
                "cancelled"
            } else {
                "error"
            };
            result.summary = error;
            steps.push(result);
            break;
        }
        if !source_prepared
            && matches!(
                step,
                Step::CheckPage | Step::VerifySelectedRuntime | Step::ReplayFixture
            )
        {
            result.summary = "Source analysis must complete before execution.".into();
            steps.push(result);
            continue;
        }
        let (tool, args) = match step {
            Step::AnalyzeAndDraft => continue,
            Step::Explain => (
                "project_explain_source",
                json!({"workspace_id": req.workspace_id, "question": req.prompt}),
            ),
            Step::CodeQuality => (
                "project_review_source",
                json!({"workspace_id": req.workspace_id}),
            ),
            Step::CompareGit => (
                "project_compare_revisions",
                json!({"workspace_id":req.workspace_id,"base":req.base.as_deref().unwrap_or("HEAD~1"),"head":req.head.as_deref().unwrap_or("HEAD")}),
            ),
            Step::CheckPage => (
                "project_review_page",
                json!({"workspace_id":req.workspace_id,"goal":req.prompt,"web":req.web}),
            ),
            Step::ReplayFixture => ("approved_web_replay", json!({"confirmed":true})),
            Step::VerifySelectedRuntime if desktop_block.is_some() => {
                let reason = desktop_block.as_deref().unwrap_or_default().to_owned();
                result.status = "blocked";
                result.summary = reason.clone();
                result.checks.push(RuntimeCheck {
                    title: "Prepare desktop target".into(),
                    status: "blocked".into(),
                    detail: reason,
                    cleanup: false,
                    kind: Some("preflight".into()),
                    target_control: None,
                    expected_route: None,
                    observed_route: None,
                    assertion: None,
                });
                steps.push(result);
                continue;
            }
            Step::VerifySelectedRuntime => (
                "project_run_universal_qa",
                json!({
                    "workspace_id":req.workspace_id,
                    "goal":req.prompt,
                    "confirmed":true,
                    "web":req.web,
                    "qa_brief":planning_brief,
                    "history_context":history_hints.join(" ")
                }),
            ),
        };
        if step == Step::VerifySelectedRuntime {
            *progress
                .prepared_qa
                .lock()
                .map_err(|_| "Analysis state unavailable.")? = Some(
                crate::universal_qa::PreparedQa::new(
                    &req.workspace_id,
                    &req.prompt,
                    if adaptive_browser {
                        &qa_brief
                    } else {
                        &planning_brief
                    },
                    graph_summary.as_ref(),
                )
                .with_context(history_text.clone(), requirement_context.clone())
                .with_router(
                    router_decision.clone(),
                    graph_config.clone(),
                    approval_scope.clone(),
                ),
            );
        }
        result.tool = Some(tool);
        match (services.call_tool)(tool, &args, progress) {
            Err(error) => {
                tool_decisions.push(config::ToolDecisionLog::record(
                    "Executor",
                    tool,
                    format!("Step '{}' execution failed", title(step)),
                    "planner.step",
                    true,
                    "error",
                ));
                if progress.is_cancelled() {
                    result.status = "cancelled";
                }
                result.summary = error;
            }
            Ok(mut output) => {
                evidence.interpret(step, &req.prompt, &mut result, &mut output);
                tool_decisions.push(config::ToolDecisionLog::record(
                    "Executor",
                    tool,
                    format!("Execute planned step '{}'", title(step)),
                    "planner.step",
                    true,
                    result.status,
                ));
                records.push(json!({"tool":tool,"result":output}));
            }
        }
        let failed_step = matches!(result.status, "failed" | "error" | "inconclusive");
        // Adaptive writes already recover in-session. A fresh browser loses the
        // dispatch ledger and could repeat a registration or booking.
        let can_replan = failed_step
            && !(adaptive_browser && approval_scope.allow_writes)
            && replans_used < graph_config.max_replans
            && !progress.is_cancelled()
            && step == Step::VerifySelectedRuntime;
        steps.push(result);
        if can_replan
            && let Some(analysis) = failure_analyst::analyze_failure(
                steps.last().expect("pushed step"),
                replans_used,
                graph_config.max_replans,
                progress,
                services.request_model,
            )
            && analysis.should_replan
        {
            replans_used += 1;
            tool_decisions.push(config::ToolDecisionLog::record(
                "FailureAnalyst",
                "replan",
                analysis.rationale,
                "executor.failed_step",
                true,
                "replanned",
            ));
            pending_steps.insert(idx, step);
        }
        if progress.is_cancelled() {
            break;
        }
    }
    if router_decision.as_ref().is_some_and(|r| r.needs_ui_review) {
        let url = req
            .web
            .as_ref()
            .and_then(|w| w.get("url").and_then(Value::as_str))
            .unwrap_or("http://127.0.0.1:4173/");
        let ui_ok =
            (services.call_tool)("cdp_style_contrast_audit", &json!({"url": url}), progress)
                .is_ok();
        tool_decisions.push(config::ToolDecisionLog::record(
            "Executor",
            "cdp_style_contrast_audit",
            "Run on-demand UI style and contrast audit",
            "router.needs_ui_review",
            true,
            if ui_ok { "completed" } else { "unavailable" },
        ));
    }
    let (_obs_telemetry, obs_decisions) = obs_guard.collect_and_stop();
    tool_decisions.extend(obs_decisions);
    let (verifier_checks, verifier_decisions) = verifier::run(
        router_decision
            .as_ref()
            .is_some_and(|r| r.needs_verifier_oracles),
        &evidence,
        progress,
    );
    tool_decisions.extend(verifier_decisions);
    if !verifier_checks.is_empty() {
        steps.push(QaStepResult {
            title: "Verify independent oracles",
            tool: Some("evaluate_outcomes"),
            status: if verifier_checks.iter().any(|c| c.status == "failed") {
                "failed"
            } else {
                "passed"
            },
            summary: format!(
                "Evaluated {} independent oracle check(s).",
                verifier_checks.len()
            ),
            artifacts: Vec::new(),
            checks: verifier_checks,
        });
    }
    let verdict_assessment = evaluate_workflow_verdict(&steps, &evidence);
    if verdict_assessment.verdict == evidence_bundle::ExecutionVerdict::Failed {
        let bug_ok = (services.call_tool)("qa_bug_sheet", &json!({}), progress).is_ok();
        tool_decisions.push(config::ToolDecisionLog::record(
            "Reporter",
            "qa_bug_sheet",
            "Generate bug sheet for failed verification verdict",
            "verifier.failed",
            true,
            if bug_ok { "completed" } else { "unavailable" },
        ));
    }
    crate::studio_log::log(
        "WORKFLOW",
        format!(
            "finished workspace={} elapsed={}ms steps={} verdict={} oracle={}",
            req.workspace_id,
            started.elapsed().as_millis(),
            steps.len(),
            verdict_assessment.verdict.label(),
            verdict_assessment.has_independent_oracle
        ),
    );
    records.push(json!({"tool": "tool_decisions", "result": tool_decisions}));
    let _ = progress.phase("Saving the QA workflow report and MCP evidence");
    let directory = report::ReportEvidence {
        steps: &steps,
        records: &records,
        cases: cases.as_ref(),
        graph_summary: graph_summary.as_ref(),
        backend_logs: evidence.backend_logs.as_ref(),
        network_lab: evidence.network_lab.as_ref(),
        console_issues: evidence.console_issues.as_ref(),
        verdict: verdict_assessment.verdict,
        has_independent_oracle: verdict_assessment.has_independent_oracle,
        verdict_reason: verdict_assessment.reason.as_deref(),
        capabilities: &capabilities,
        progress: progress.snapshot(),
        elapsed_ms: started.elapsed().as_millis(),
    }
    .save(
        &root,
        &req.workspace_id,
        &planner,
        &req.prompt,
        source_revision_at_start.as_deref(),
    )?;
    Ok(QaWorkflow {
        planner,
        steps,
        run_id: directory
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        directory: directory.display().to_string(),
        graph_snapshot,
        code: evidence.code,
        page: evidence.page,
        screenshot: evidence.screenshot,
        captures: evidence.captures,
        draft_cases: cases,
        graph_summary,
        backend_logs: evidence.backend_logs,
        network_lab: evidence.network_lab,
        console_issues: evidence.console_issues,
        source_revision_at_start,
        verdict: verdict_assessment.verdict,
        verdict_reason: verdict_assessment.reason,
        tool_decisions,
        capabilities,
    })
}

struct VerdictAssessment {
    verdict: evidence_bundle::ExecutionVerdict,
    has_independent_oracle: bool,
    reason: Option<String>,
}

/// Recomputes the universal runtime verdict from the captured tool result in a
/// saved `mcp-evidence.json` report, without contacting the target.
pub fn replay_universal_verdict(
    report: &Value,
) -> Result<evidence_bundle::ExecutionVerdict, String> {
    let mut results = report["mcp_results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|record| record["tool"] == "project_run_universal_qa");
    let record = results
        .next()
        .ok_or("The report has no universal runtime result.")?;
    if results.next().is_some() || !record["result"]["steps"].is_array() {
        return Err("The report has ambiguous or invalid universal runtime evidence.".into());
    }
    let mut output = record["result"].clone();
    output["artifacts"] = json!([]);
    let mut step = QaStepResult {
        title: Step::VerifySelectedRuntime.title(),
        tool: Some("project_run_universal_qa"),
        status: "inconclusive",
        summary: String::new(),
        artifacts: Vec::new(),
        checks: Vec::new(),
    };
    let mut evidence = StepEvidence::default();
    evidence.interpret(Step::VerifySelectedRuntime, "", &mut step, &mut output);
    Ok(evaluate_workflow_verdict(&[step], &evidence).verdict)
}

fn is_runtime_step(step: &QaStepResult) -> bool {
    matches!(
        step.tool,
        Some("project_run_universal_qa" | "approved_web_replay" | "project_review_page")
    ) || step.title == Step::VerifySelectedRuntime.title()
        || step.title == "Verify the requested behavior through the chat interface"
        || step.title == Step::ReplayFixture.title()
        || step.title == Step::CheckPage.title()
}

fn is_independent_oracle_check(check: &RuntimeCheck) -> bool {
    if check.cleanup
        || matches!(
            check.kind.as_deref(),
            Some("supporting" | "http_transport" | "ui" | "ui_agent" | "llm_review")
        )
    {
        return false;
    }
    if check
        .assertion
        .as_ref()
        .and_then(|v| v.get("judged_by").and_then(Value::as_str))
        == Some("llm")
    {
        return false;
    }
    if matches!(
        check.kind.as_deref(),
        Some(
            "api"
                | "db"
                | "database"
                | "sql"
                | "http"
                | "backend"
                | "backend_mcp"
                | "contract"
                | "log"
                | "backend_logs"
        )
    ) {
        return true;
    }
    if check
        .assertion
        .as_ref()
        .and_then(|v| v.get("type").and_then(Value::as_str))
        .is_some_and(|t| {
            matches!(
                t,
                "api" | "http" | "sql" | "db" | "database" | "backend" | "contract" | "log"
            )
        })
    {
        return true;
    }
    // A title or background traffic alone cannot establish a business assertion.
    false
}

fn evaluate_workflow_verdict(steps: &[QaStepResult], evidence: &StepEvidence) -> VerdictAssessment {
    let runtime_steps: Vec<&QaStepResult> = steps.iter().filter(|s| is_runtime_step(s)).collect();
    if runtime_steps.is_empty() {
        let verdict = evidence_bundle::evaluate_independent_verdict(false, None, &[], false, true);
        return VerdictAssessment {
            verdict,
            has_independent_oracle: false,
            reason: Some("No runtime verification step was executed.".into()),
        };
    }

    let mut blocked_reason: Option<String> = None;
    let mut checks = Vec::new();
    let mut has_independent_oracle = false;
    let mut executed = false;

    for step in &runtime_steps {
        if step.status == "blocked" {
            if blocked_reason.is_none() {
                blocked_reason = Some(if step.summary.trim().is_empty() {
                    format!("{} was blocked.", step.title)
                } else {
                    step.summary.clone()
                });
            }
            continue;
        }
        if step.status == "cancelled" {
            if blocked_reason.is_none() {
                blocked_reason = Some(format!("{} was cancelled.", step.title));
            }
            continue;
        }

        executed = true;
        for check in &step.checks {
            if check.kind.as_deref() == Some("supporting") && check.status == "observed" {
                continue;
            }
            if is_independent_oracle_check(check)
                && matches!(check.status.as_str(), "passed" | "failed")
            {
                has_independent_oracle = true;
            }
            if check.status == "blocked" && blocked_reason.is_none() {
                blocked_reason = Some(if check.detail.trim().is_empty() {
                    format!("Check '{}' was blocked.", check.title)
                } else {
                    check.detail.clone()
                });
            }
            checks.push(evidence_bundle::BundleCheckRecord {
                id: check.assertion.as_ref().and_then(|a| a["id"].as_str())
                    .unwrap_or(&check.title).to_owned(),
                title: check.title.clone(),
                status: check.status.clone(),
                expected: check.assertion.as_ref()
                    .filter(|a| a["type"] == "api")
                    .map(|a| json!({"target": a["target"], "status": a["expected_status"], "contains": a["expected_contains"]}).to_string())
                    .or_else(|| check.expected_route.clone())
                    .unwrap_or_else(|| "Pass".into()),
                actual: check.detail.clone(),
                kind: check.kind.clone(),
            });
        }

        if step.checks.is_empty() {
            let status = match step.status {
                "passed" => "passed",
                "failed" => "failed",
                "error" => "error",
                _ => "unverified",
            };
            checks.push(evidence_bundle::BundleCheckRecord {
                id: step.title.into(),
                title: step.title.into(),
                status: status.into(),
                expected: "Runtime verification passes".into(),
                actual: step.summary.clone(),
                kind: None,
            });
        } else if matches!(step.status, "incomplete" | "inconclusive")
            && !step.checks.iter().any(|c| {
                matches!(
                    c.status.as_str(),
                    "failed" | "error" | "unverified" | "skipped" | "not_executed" | "inconclusive"
                )
            })
        {
            checks.push(evidence_bundle::BundleCheckRecord {
                id: "required-evidence".into(),
                title: "Required runtime evidence".into(),
                status: "unverified".into(),
                expected: "All required runtime evidence captured".into(),
                actual: step.summary.clone(),
                kind: Some("evidence".into()),
            });
        } else if matches!(step.status, "failed" | "error")
            && !step
                .checks
                .iter()
                .any(|c| matches!(c.status.as_str(), "failed" | "error"))
        {
            checks.push(evidence_bundle::BundleCheckRecord {
                id: step.title.into(),
                title: step.title.into(),
                status: step.status.into(),
                expected: "Runtime verification passes".into(),
                actual: step.summary.clone(),
                kind: None,
            });
        }
    }

    if let Some(logs) = &evidence.backend_logs {
        let http_5xx = logs["http_5xx"].as_u64().unwrap_or(0);
        let panics = logs["panics"].as_u64().unwrap_or(0);
        let unexpected = logs["unexpected_errors"].as_u64().unwrap_or(0);
        has_independent_oracle |= http_5xx > 0 || panics > 0 || unexpected > 0;
        if (http_5xx > 0 || panics > 0 || unexpected > 0)
            && !checks
                .iter()
                .any(|c| matches!(c.status.as_str(), "failed" | "error") && c.id == "backend-logs")
        {
            checks.push(evidence_bundle::BundleCheckRecord {
                id: "backend-logs".into(),
                title: "Backend logs".into(),
                status: "failed".into(),
                expected: "0 HTTP 5xx, panics, or unexpected errors".into(),
                actual: format!(
                    "http_5xx={http_5xx}, panics={panics}, unexpected_errors={unexpected}"
                ),
                kind: Some("backend_logs".into()),
            });
        }
    }

    if let Some(net) = &evidence.network_lab {
        let http_5xx = net["http_5xx"].as_u64().unwrap_or(0);
        let has_api_2xx = net["requests"].as_array().into_iter().flatten().any(|r| {
            let status = r["status"].as_u64().unwrap_or(0);
            let url = r["url"].as_str().unwrap_or_default();
            (200..300).contains(&status) && url.contains("/api/")
        });
        has_independent_oracle |= http_5xx > 0 || has_api_2xx;
        if http_5xx > 0
            && !checks.iter().any(|c| {
                matches!(c.status.as_str(), "failed" | "error") && c.id == "network-lab-5xx"
            })
        {
            checks.push(evidence_bundle::BundleCheckRecord {
                id: "network-lab-5xx".into(),
                title: "Network HTTP 5xx check".into(),
                status: "failed".into(),
                expected: "0 HTTP 5xx responses".into(),
                actual: format!("http_5xx={http_5xx}"),
                kind: Some("http".into()),
            });
        }
    }

    let has_failure = checks
        .iter()
        .any(evidence_bundle::BundleCheckRecord::is_failure);
    let effective_blocked = if has_failure && executed {
        None
    } else {
        blocked_reason.as_deref()
    };

    let verdict = evidence_bundle::evaluate_independent_verdict(
        executed,
        effective_blocked,
        &checks,
        has_independent_oracle,
        false,
    );
    let skipped_titles: Vec<String> = checks
        .iter()
        .filter(|c| matches!(c.status.as_str(), "skipped" | "not_executed" | "unverified"))
        .map(|c| c.title.clone())
        .collect();
    let reason = if let Some(b) = effective_blocked {
        Some(b.to_owned())
    } else if verdict == evidence_bundle::ExecutionVerdict::UnableToVerify
        && checks
            .iter()
            .any(evidence_bundle::BundleCheckRecord::is_transport_error)
    {
        Some("The HTTP response could not be verified at the transport layer.".into())
    } else if verdict == evidence_bundle::ExecutionVerdict::UnableToVerify
        && !has_independent_oracle
    {
        Some("UI or step output alone without an independent backend, API, database, or network oracle cannot pass.".into())
    } else if verdict == evidence_bundle::ExecutionVerdict::PartialExecution
        && !skipped_titles.is_empty()
    {
        Some(format!(
            "Skipped or unverified coverage: {}.",
            skipped_titles.join(", ")
        ))
    } else {
        None
    };

    VerdictAssessment {
        verdict,
        has_independent_oracle,
        reason,
    }
}

fn requests_database_check(prompt: &str) -> bool {
    prompt
        .to_ascii_lowercase()
        .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
        .any(|word| {
            matches!(
                word,
                "sqlite" | "database" | "db" | "sql" | "schema" | "table" | "column" | "persisted"
            )
        })
}

fn format_missing_environment_summary(
    missing: &[String],
    req: &QaRequest,
    routing: &planning::RuntimeRouting,
    schema_run: bool,
) -> Option<String> {
    let omit_sqlite = !schema_run
        && !requests_database_check(&req.prompt)
        && (req.web.is_some() || routing.run_ui);
    let filtered: Vec<&str> = missing
        .iter()
        .map(String::as_str)
        .filter(|item| !(omit_sqlite && item.to_ascii_lowercase().contains("sqlite")))
        .collect();
    if filtered.is_empty() {
        None
    } else {
        Some(format!("Missing environment: {}", filtered.join(" ")))
    }
}

fn format_skipped_coverage_summary(
    skipped_paths: usize,
    parse_errors: usize,
    unsupported_files: usize,
) -> Option<String> {
    let mut parts = Vec::new();
    if skipped_paths > 0 {
        parts.push(format!("{skipped_paths} skipped path(s)"));
    }
    if parse_errors > 0 {
        parts.push(format!("{parse_errors} parse error(s)"));
    }
    if unsupported_files > 0 {
        parts.push(format!("{unsupported_files} unsupported file(s)"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("Skipped coverage: {}.", parts.join(", ")))
    }
}

fn is_read_only_analysis_prompt(prompt: &str) -> bool {
    let lower = prompt.to_ascii_lowercase();
    let asks_analysis = [
        "explain",
        "how does",
        "code quality",
        "review source",
        "compare git",
        "git diff",
        "summarize",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    if !asks_analysis {
        return false;
    }
    let asks_runtime = [
        "test", "check", "verify", "create", "run", "login", "click", "open", "submit", "can ",
        "working",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    !asks_runtime
}

fn desktop_preflight_block(req: &QaRequest, root: &std::path::Path) -> Option<String> {
    if req.web.is_some() || is_read_only_analysis_prompt(&req.prompt) {
        return None;
    }
    let profile = crate::workspace::profile::load_or_discover(&req.workspace_id).ok()?;
    if profile.app_type != crate::workspace::profile::AppKind::Tauri {
        return None;
    }
    if let Err(reason) = crate::workspace::profile::approved_desktop(root, &profile) {
        return Some(reason);
    }
    if !profile.api_checks.is_empty()
        || profile
            .database
            .as_ref()
            .is_some_and(|db| !db.read_only_checks.is_empty())
    {
        return Some(
            "This desktop runner cannot run host API or database assertions. Select an isolated desktop-only test profile.".into(),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::planning::{default_routing, local_plan, parse_dispatch_plan};
    use super::*;

    fn request(prompt: &str) -> QaRequest {
        QaRequest {
            workspace_id: "fixture".into(),
            prompt: prompt.into(),
            web: None,
            base: None,
            head: None,
            history: Vec::new(),
        }
    }

    #[test]
    fn followup_and_natural_chat_order_route_to_runtime_and_backend() {
        let mut followup = request("can you check those");
        followup.history.push(QaTurnContext {
            prompt: "check the ai assistant can do the order form the chat conversation".into(),
            verdict: "1 need follow-up".into(),
            response: String::new(),
            blocker: None,
            focus: vec![crate::workspace::SourceFocus {
                path: "frontend/src/components/chat/ChatMessage.jsx".into(),
                name: "OrderItemsBuilder".into(),
                line: Some(741),
            }],
        });
        assert_eq!(
            local_plan(&followup),
            [Step::AnalyzeAndDraft, Step::VerifySelectedRuntime]
        );
        let (_, hints, _) = history_summary(&followup);
        let routing = default_routing(&followup, &hints);
        assert_eq!(routing.intent, "chat_order");
        assert!(routing.run_backend_mcp);
        assert!(routing.scan_backend_logs);

        let direct = request("check the ai assistant can do the order form the chat conversation");
        let direct_routing = default_routing(&direct, &[]);
        assert_eq!(direct_routing.intent, "chat_order");
        assert!(direct_routing.run_backend_mcp);

        let multi = request(
            "open as admin and create the store user and make order using the that store user using the chat",
        );
        let multi_routing = default_routing(&multi, &[]);
        assert_eq!(multi_routing.intent, "dynamic_scenario");
        assert!(multi_routing.run_ui);
        assert!(multi_routing.scan_backend_logs);

        let btn_check = request("check inventory button is working or not");
        let btn_routing = default_routing(&btn_check, &[]);
        assert_eq!(btn_routing.intent, "dynamic_scenario");
        assert!(btn_routing.run_ui);
        assert!(!btn_routing.run_backend_mcp);
    }

    #[test]
    fn compound_request_keeps_source_and_runtime_intents() {
        let req = request(
            "Explain the code and check whether the login button is working, then make a QA report",
        );
        assert_eq!(
            local_plan(&req),
            [
                Step::AnalyzeAndDraft,
                Step::Explain,
                Step::VerifySelectedRuntime
            ]
        );
    }

    #[test]
    fn fixture_requires_explicit_execution_scope() {
        assert!(
            local_plan(&request("Explain the code and run WEB-FORM-001"))
                .contains(&Step::ReplayFixture)
        );
        for prompt in [
            "Explain how to run WEB-FORM-001",
            "Explain the code and do not run WEB-FORM-001",
            "Check the button",
        ] {
            assert!(!local_plan(&request(prompt)).contains(&Step::ReplayFixture));
        }
    }

    #[test]
    fn login_check_requires_source_and_runtime_while_drafting_is_static() {
        assert_eq!(
            local_plan(&request("Check the login button")),
            [Step::AnalyzeAndDraft, Step::VerifySelectedRuntime]
        );
        for prompt in [
            "Draft test cases for login and orders",
            "Check the login button but do not run the app",
        ] {
            assert_eq!(local_plan(&request(prompt)), [Step::AnalyzeAndDraft]);
        }
    }

    #[test]
    fn audited_paraphrases_share_the_execution_gate_with_chat() {
        use crate::agent::{ChatIntent, chat_intent};
        for prompt in [
            "Check the login button",
            "Does the login button work?",
            "Is sign-in working?",
            "Try logging in",
            "Check logout",
            "Test logout",
            "Verify sorting",
            "Is sorting working?",
            "Click Save",
        ] {
            assert_eq!(chat_intent(prompt), ChatIntent::Execution, "{prompt}");
            assert!(
                local_plan(&request(prompt)).contains(&Step::VerifySelectedRuntime),
                "{prompt}"
            );
        }
        for prompt in [
            "How does the login button work?",
            "Draft login test cases",
            "Do not click Save",
            "Click the button",
            "Click it",
            "Why did the previous test fail?",
        ] {
            assert_ne!(chat_intent(prompt), ChatIntent::Execution, "{prompt}");
            assert!(
                !local_plan(&request(prompt)).contains(&Step::VerifySelectedRuntime),
                "{prompt}"
            );
        }
    }

    #[test]
    fn live_control_checks_use_the_url_as_target_without_an_unrequested_page_assertion() {
        let mut test = request("Click View details and verify visible text 'Item details'");
        test.web = Some(json!({"url":"http://127.0.0.1:3000/"}));
        assert_eq!(
            local_plan(&test),
            [Step::AnalyzeAndDraft, Step::VerifySelectedRuntime]
        );
        test.web = Some(json!({"url":"http://127.0.0.1:3000/", "status":200}));
        assert_eq!(
            local_plan(&test),
            [Step::AnalyzeAndDraft, Step::VerifySelectedRuntime]
        );
        test.prompt = "Check the supplied page HTTP status".into();
        assert_eq!(local_plan(&test), [Step::CheckPage]);
    }

    #[test]
    fn model_proposal_cannot_turn_a_draft_into_a_runtime_run() {
        fn propose_execution(
            _: &str,
            _: &str,
            _: &'static str,
            _: &RunProgress,
        ) -> Result<(String, String), String> {
            Ok((
                "test planner".into(),
                json!({
                    "steps": ["replay_fixture", "check_page", "verify_selected_runtime"]
                })
                .to_string(),
            ))
        }

        let (_, plan, _) = plan_with_context(
            &request("Draft test cases for login and do not run the app"),
            "",
            "",
            &[],
            &RunProgress::default(),
            propose_execution,
        )
        .unwrap();
        assert_eq!(plan, [Step::AnalyzeAndDraft]);
    }

    #[test]
    fn conversation_is_kept_as_the_requested_surface() {
        for prompt in [
            "check the chatbot can order a product",
            "no no i have ai assistant check that can make order or not",
            "check the ai assitent is working or not",
        ] {
            assert!(
                requests_conversation(prompt),
                "expected chat surface for {prompt}"
            );
            assert_eq!(
                local_plan(&request(prompt)),
                [Step::AnalyzeAndDraft, Step::VerifySelectedRuntime]
            );
        }
        assert!(!requests_conversation("Check the Create Order button"));
        let mut scoped = request("Check whether the chatbot can order a product");
        scoped.web = Some(json!({"url":"http://127.0.0.1:3000/"}));
        assert_eq!(
            local_plan(&scoped),
            [Step::AnalyzeAndDraft, Step::VerifySelectedRuntime]
        );
    }

    #[test]
    fn imperative_multi_actor_chat_request_plans_runtime_and_parses_wrapped_json() {
        let prompt = "create the user as the sales_user and store_user using the admin account and add the inventory one product using store_user and make order using the sales_user using the chat";
        assert_eq!(
            local_plan(&request(prompt)),
            [Step::AnalyzeAndDraft, Step::VerifySelectedRuntime]
        );

        let wrapped = "<think>planning</think>\nHere is the plan:\n```json\n{\"steps\":[\"analyze_and_draft\",\"unknown_step\",\"verify_selected_runtime\"],\"execution_intent\":\"dynamic_scenario\",\"run_ui\":true,\"run_backend_mcp\":true,\"scan_backend_logs\":true,\"rationale\":null}\n```\nDone.";
        let parsed = parse_dispatch_plan(wrapped).expect("wrapped plan parses");
        assert_eq!(
            parsed.steps,
            [Step::AnalyzeAndDraft, Step::VerifySelectedRuntime]
        );
        assert_eq!(parsed.execution_intent, "dynamic_scenario");
        assert_eq!(parsed.run_ui, Some(true));
        assert_eq!(parsed.rationale, "");
    }

    #[test]
    fn qa_turn_context_preserves_response_and_history_summary_includes_it() {
        let mut req: QaRequest = serde_json::from_value(json!({
            "workspace_id": "folder-0123456789abcdef0123456789abcdef",
            "prompt": "why did that fail?",
            "history": [
                {
                    "prompt": "Check order creation",
                    "verdict": "1 failed · 2 passed"
                },
                {
                    "prompt": "Place order for QA-PROD-01",
                    "verdict": "failed",
                    "response": "Place order failed: customer full name input was disabled on ChatMessage.jsx"
                }
            ]
        }))
        .expect("deserialize request with optional response");
        assert_eq!(req.history[0].response, "");
        assert!(req.history[1].response.contains("ChatMessage.jsx"));

        let (_focus, _hints, summary) = history_summary(&req);
        assert!(summary.contains("Place order failed: customer full name input was disabled"));
        req.history.clear();
        let (_empty_focus, _empty_hints, empty_summary) = history_summary(&req);
        assert!(empty_summary.is_empty());
    }

    #[test]
    fn verdict_connects_to_runtime_evidence_and_rejects_ui_only_or_missing_evidence() {
        use evidence_bundle::ExecutionVerdict;

        // 1. Draft / code-only workflow cannot pass -> NotExecuted.
        let draft_only = vec![QaStepResult {
            title: Step::AnalyzeAndDraft.title(),
            tool: Some("project_plan_cases"),
            status: "completed",
            summary: "Drafted 3 cases.".into(),
            artifacts: Vec::new(),
            checks: Vec::new(),
        }];
        let draft_verdict = evaluate_workflow_verdict(&draft_only, &StepEvidence::default());
        assert_eq!(draft_verdict.verdict, ExecutionVerdict::NotExecuted);
        assert!(!draft_verdict.has_independent_oracle);

        // 2. Blocked runtime step -> Blocked.
        let blocked_steps = vec![QaStepResult {
            title: Step::VerifySelectedRuntime.title(),
            tool: Some("project_run_universal_qa"),
            status: "blocked",
            summary: "Missing local runtime profile.".into(),
            artifacts: Vec::new(),
            checks: Vec::new(),
        }];
        let blocked_verdict = evaluate_workflow_verdict(&blocked_steps, &StepEvidence::default());
        assert_eq!(blocked_verdict.verdict, ExecutionVerdict::Blocked);

        // 3. UI-only success without independent backend/DB/network oracle -> UnableToVerify.
        let mut ui_only_ev = StepEvidence::default();
        let mut ui_only_step = QaStepResult {
            title: Step::VerifySelectedRuntime.title(),
            tool: Some("project_run_universal_qa"),
            status: "blocked",
            summary: String::new(),
            artifacts: Vec::new(),
            checks: Vec::new(),
        };
        let mut ui_only_output = json!({
            "aggregate_status": "passed",
            "steps": [
                {
                    "step_id": "Click Save button",
                    "status": "passed",
                    "detail": "Toast appeared",
                    "kind": "ui",
                    "target_control": "#save-btn"
                },
                {
                    "step_id": "Cleanup",
                    "status": "passed",
                    "detail": "Closed browser",
                    "kind": "cleanup"
                }
            ]
        });
        ui_only_ev.interpret(
            Step::VerifySelectedRuntime,
            "check save",
            &mut ui_only_step,
            &mut ui_only_output,
        );
        ui_only_ev.network_lab = Some(json!({"total_requests": 8, "http_5xx": 0}));
        ui_only_ev.backend_logs = Some(json!({"total_events": 9}));
        let ui_only_verdict = evaluate_workflow_verdict(&[ui_only_step], &ui_only_ev);
        assert_eq!(ui_only_verdict.verdict, ExecutionVerdict::UnableToVerify);
        assert!(!ui_only_verdict.has_independent_oracle);

        // 4. Missing required evidence (missing requested screenshot) -> PartialExecution, never Passed.
        let mut page_ev = StepEvidence::default();
        let mut page_step = QaStepResult {
            title: Step::CheckPage.title(),
            tool: Some("project_review_page"),
            status: "blocked",
            summary: String::new(),
            artifacts: Vec::new(),
            checks: Vec::new(),
        };
        let mut page_output = json!({
            "cases": [{"id": "HTTP-01", "status": "passed", "detail": "200 OK"}],
            "screenshot": null
        });
        page_ev.interpret(
            Step::CheckPage,
            "Check page and take a screenshot",
            &mut page_step,
            &mut page_output,
        );
        assert_eq!(page_step.status, "incomplete");
        let page_verdict = evaluate_workflow_verdict(&[page_step], &page_ev);
        assert_eq!(page_verdict.verdict, ExecutionVerdict::PartialExecution);

        // 5. Backend log HTTP 5xx fails the run even if UI check passed.
        let mut err_ev = StepEvidence::default();
        let mut err_step = QaStepResult {
            title: Step::VerifySelectedRuntime.title(),
            tool: Some("project_run_universal_qa"),
            status: "blocked",
            summary: String::new(),
            artifacts: Vec::new(),
            checks: Vec::new(),
        };
        let mut err_output = json!({
            "aggregate_status": "passed",
            "steps": [
                {"step_id": "Click Save button", "status": "passed", "detail": "OK", "kind": "ui"}
            ],
            "backend_logs": {"total_events": 4, "http_5xx": 1, "panics": 0, "unexpected_errors": 0}
        });
        err_ev.interpret(
            Step::VerifySelectedRuntime,
            "check save",
            &mut err_step,
            &mut err_output,
        );
        let err_verdict = evaluate_workflow_verdict(&[err_step], &err_ev);
        assert_eq!(err_verdict.verdict, ExecutionVerdict::Failed);
        assert!(err_verdict.has_independent_oracle);

        // 6. UI + independent API/DB oracle all passing -> Passed.
        let mut pass_ev = StepEvidence::default();
        let mut pass_step = QaStepResult {
            title: Step::VerifySelectedRuntime.title(),
            tool: Some("project_run_universal_qa"),
            status: "blocked",
            summary: String::new(),
            artifacts: Vec::new(),
            checks: Vec::new(),
        };
        let mut pass_output = json!({
            "aggregate_status": "passed",
            "steps": [
                {"step_id": "Click Save button", "status": "passed", "detail": "OK", "kind": "ui"},
                {"step_id": "Verify order API", "status": "passed", "detail": "200 OK", "kind": "api"},
                {"step_id": "Verify SQLite row", "status": "passed", "detail": "1 row", "kind": "db"}
            ],
            "backend_logs": {"total_events": 3, "http_5xx": 0, "panics": 0, "unexpected_errors": 0}
        });
        pass_ev.interpret(
            Step::VerifySelectedRuntime,
            "check order save",
            &mut pass_step,
            &mut pass_output,
        );
        let pass_verdict = evaluate_workflow_verdict(&[pass_step], &pass_ev);
        assert_eq!(pass_verdict.verdict, ExecutionVerdict::Passed);
        assert!(pass_verdict.has_independent_oracle);

        // 7. Capability assessment integrates with report rendering.
        let temp = std::env::temp_dir().join(format!("qa-wf-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        std::fs::write(temp.join("Cargo.toml"), "[package]\nname=\"demo\"\n").unwrap();
        let caps = readiness::assess_workspace_capabilities("nonexistent-ws", &temp);
        assert!(caps.existing_tests.supported);
        assert!(!caps.missing_environment.is_empty());
        let md = report::ReportEvidence {
            steps: &[],
            records: &[],
            cases: None,
            graph_summary: None,
            backend_logs: None,
            network_lab: None,
            console_issues: None,
            verdict: pass_verdict.verdict,
            has_independent_oracle: pass_verdict.has_independent_oracle,
            verdict_reason: pass_verdict.reason.as_deref(),
            capabilities: &caps,
            progress: Default::default(),
            elapsed_ms: 10,
        }
        .render(&temp, "local", "verify order");
        assert!(md.contains("## Independent verdict"));
        assert!(md.contains("Status: Passed"));
        assert!(md.contains("## Target capabilities"));
        assert!(md.contains("cargo test"));
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn web_ui_goals_omit_unrelated_sqlite_missing_environment_message() {
        let missing = vec![
            "Chromium browser executable not found for web execution.".to_owned(),
            "Configure a workspace-relative SQLite fixture and read-only assertions in the runtime profile.".to_owned(),
        ];
        let ui_routing = planning::RuntimeRouting {
            intent: "dynamic_scenario".into(),
            run_ui: true,
            run_backend_mcp: false,
            scan_backend_logs: false,
            rationale: String::new(),
        };
        let web_req = request("Check the login button");
        let summary = format_missing_environment_summary(&missing, &web_req, &ui_routing, false)
            .expect("chromium message remains");
        assert!(summary.contains("Chromium browser"));
        assert!(!summary.contains("SQLite"));

        let sqlite_only = vec![missing[1].clone()];
        assert_eq!(
            format_missing_environment_summary(&sqlite_only, &web_req, &ui_routing, false),
            None
        );

        let schema_req = request("Check sqlite schema for orders");
        let schema_summary =
            format_missing_environment_summary(&sqlite_only, &schema_req, &ui_routing, true)
                .expect("schema run keeps sqlite message");
        assert!(schema_summary.contains("SQLite"));
    }

    #[test]
    fn skipped_coverage_is_surfaced_from_analysis_and_partial_verdict() {
        let summary = format_skipped_coverage_summary(3, 1, 4).unwrap();
        assert_eq!(
            summary,
            "Skipped coverage: 3 skipped path(s), 1 parse error(s), 4 unsupported file(s)."
        );
        assert_eq!(format_skipped_coverage_summary(0, 0, 0), None);

        let mut ev = StepEvidence::default();
        let mut step = QaStepResult {
            title: Step::VerifySelectedRuntime.title(),
            tool: Some("project_run_universal_qa"),
            status: "blocked",
            summary: String::new(),
            artifacts: Vec::new(),
            checks: Vec::new(),
        };
        let mut output = json!({
            "aggregate_status": "passed",
            "steps": [
                {"step_id": "Verify API", "status": "passed", "detail": "200 OK", "kind": "api"},
                {"step_id": "Verify SQLite row", "status": "skipped", "detail": "Not configured", "kind": "db"}
            ]
        });
        ev.interpret(
            Step::VerifySelectedRuntime,
            "check order",
            &mut step,
            &mut output,
        );
        let assessment = evaluate_workflow_verdict(&[step], &ev);
        assert_eq!(
            assessment.verdict,
            evidence_bundle::ExecutionVerdict::PartialExecution
        );
        assert_eq!(
            assessment.reason.as_deref(),
            Some("Skipped or unverified coverage: Verify SQLite row.")
        );
    }

    #[test]
    fn web_agent_llm_judgement_cannot_produce_pass_without_independent_oracle() {
        let mut ev = StepEvidence::default();
        let mut step = QaStepResult {
            title: Step::VerifySelectedRuntime.title(),
            tool: Some("project_run_universal_qa"),
            status: "blocked",
            summary: String::new(),
            artifacts: Vec::new(),
            checks: Vec::new(),
        };
        let check = crate::universal_qa::web_agent::objective_check(
            "passed",
            "LLM judged coverage complete.",
            &[json!({"turn": 1, "action": "click", "observed_after_action": true})],
        );
        let mut output = json!({
            "aggregate_status": "passed",
            "steps": [check]
        });
        ev.interpret(
            Step::VerifySelectedRuntime,
            "verify login button",
            &mut step,
            &mut output,
        );
        let assessment = evaluate_workflow_verdict(&[step], &ev);
        assert_eq!(
            assessment.verdict,
            evidence_bundle::ExecutionVerdict::UnableToVerify
        );
        assert!(!assessment.has_independent_oracle);
    }

    #[test]
    fn contract_with_llm_judged_by_is_not_independent_oracle() {
        let check = RuntimeCheck {
            title: "browser-objective".into(),
            status: "passed".into(),
            detail: "LLM judged".into(),
            cleanup: false,
            kind: Some("contract".into()),
            target_control: None,
            expected_route: None,
            observed_route: None,
            assertion: Some(json!({"type": "contract", "judged_by": "llm"})),
        };
        assert!(!is_independent_oracle_check(&check));
    }
}
