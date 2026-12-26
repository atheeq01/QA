use super::resolve_named_repo_dir;
use crate::universal_qa::PreparedQa;
use crate::{
    agent::skills, backend_logs, browser, business_oracle, connectors, defects, design, gitops,
    observability, policy, qa_catalog, qe, repo_library, run_progress::RunProgress, sec_api, types,
    visual_diff, windows,
};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::path::Path;

pub(super) fn project_crawl(
    obj: &Map<String, Value>,
    progress: &RunProgress,
) -> Result<Value, String> {
    let id = req_str(obj, "workspace_id")?;
    let output = crate::workspace::analyze_qa_scope(
        id,
        "Describe the project structure, routes, startup and MCP tools",
        &[],
        &[],
        progress,
    )?;
    Ok(
        json!({"workspace_id":id,"analysis_directory":output["analysis_directory"],"graph_summary":output["graph_summary"],"total_draft_cases":output["total_draft_cases"]}),
    )
}

pub(super) fn project_crawl_ui(
    obj: &Map<String, Value>,
    progress: &RunProgress,
) -> Result<Value, String> {
    let mut request = obj.clone();
    request.insert("goal".into(), json!("crawl this project"));
    project_run_universal_qa(&request, progress)
}

pub(super) fn project_plan_cases(
    obj: &Map<String, Value>,
    progress: &RunProgress,
) -> Result<Value, String> {
    if obj.get("browser_only").and_then(Value::as_bool) == Some(true) {
        return crate::workspace::analyze_browser_scope(
            req_str(obj, "workspace_id")?,
            req_str(obj, "question")?,
            progress,
        );
    }
    let focus: Vec<crate::workspace::SourceFocus> = obj
        .get("focus")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let history_hints: Vec<String> = obj
        .get("history_hints")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    crate::workspace::analyze_qa_scope(
        req_str(obj, "workspace_id")?,
        req_str(obj, "question")?,
        &focus,
        &history_hints,
        progress,
    )
}

pub(super) fn project_run_universal_qa(
    obj: &Map<String, Value>,
    progress: &RunProgress,
) -> Result<Value, String> {
    if obj.get("confirmed").and_then(Value::as_bool) != Some(true) {
        return Err("Explicitly authorize execution on the local project runtime.".into());
    }
    let workspace_id = req_str(obj, "workspace_id")?;
    let root = crate::workspace::resolve_registered(workspace_id)?;
    let goal = req_str(obj, "goal")?;
    let web = obj.get("web").filter(|v| !v.is_null());
    let qa_brief =
        resolve_universal_qa_brief(workspace_id, goal, progress, |ws_id, question, prog| {
            if crate::universal_qa::uses_browser_agent(web) {
                crate::workspace::analyze_browser_scope(ws_id, question, prog)
            } else {
                crate::workspace::analyze_qa_scope(ws_id, question, &[], &[], prog)
            }
        })?;
    crate::universal_qa::run(
        workspace_id,
        &root,
        goal,
        web,
        &qa_brief,
        obj.get("history_context")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        progress,
    )
}

fn resolve_universal_qa_brief(
    workspace_id: &str,
    goal: &str,
    progress: &RunProgress,
    analyze: impl FnOnce(&str, &str, &RunProgress) -> Result<Value, String>,
) -> Result<PreparedQa, String> {
    let prepared = progress
        .prepared_qa
        .lock()
        .map_err(|_| "Analysis state unavailable.")?
        .take();
    if let Some(analysis) = prepared
        && analysis.workspace == workspace_id
        && analysis.goal == goal
    {
        return Ok(analysis);
    }
    let output = analyze(workspace_id, goal, progress)?;
    Ok(PreparedQa::new(
        workspace_id,
        goal,
        output["qa_brief"].as_str().unwrap_or_default(),
        output.get("graph_summary"),
    ))
}

pub(super) fn project_clear_cache(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let ws_id = Some(req_str(obj, "workspace_id")?.trim());
    let include_profiles = obj
        .get("include_profiles")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    to_val(crate::workspace::clear_project_cache(
        ws_id,
        include_profiles,
    )?)
}

pub(super) fn project_explain_source(
    obj: &Map<String, Value>,
    progress: &RunProgress,
) -> Result<Value, String> {
    to_val(crate::workspace::explain_project(
        req_str(obj, "workspace_id")?,
        req_str(obj, "question")?,
        &[],
        progress,
    )?)
}

pub(super) fn project_review_source(
    obj: &Map<String, Value>,
    progress: &RunProgress,
) -> Result<Value, String> {
    let root = crate::workspace::resolve_registered(req_str(obj, "workspace_id")?)?;
    to_val(qe::boundaries::scan_repo_code_quality_with_progress(
        &root, progress,
    )?)
}

pub(super) fn project_review_trace(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let root = crate::workspace::resolve_registered(req_str(obj, "workspace_id")?)?;
    let symbol_id = req_str(obj, "symbol_id")?;
    let snapshot = req_str(obj, "snapshot")?;
    let max_depth = obj.get("max_depth").and_then(Value::as_u64).unwrap_or(3) as usize;
    to_val(crate::code_review::trace_symbol_impact(
        &root, symbol_id, snapshot, max_depth,
    )?)
}

pub(super) fn project_compare_revisions(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let root = crate::workspace::resolve_registered(req_str(obj, "workspace_id")?)?;
    to_val(gitops::func_diff::compare_repo_functions(
        &root,
        req_str(obj, "base")?,
        req_str(obj, "head")?,
    )?)
}

pub(super) fn project_review_page(
    obj: &Map<String, Value>,
    progress: &RunProgress,
) -> Result<Value, String> {
    let web = obj
        .get("web")
        .ok_or("Supply an approved loopback QA page and expected result.")?;
    let web = serde_json::from_value(web.clone()).map_err(|e| e.to_string())?;
    to_val(crate::workspace::review_project_with_progress(
        req_str(obj, "workspace_id")?,
        req_str(obj, "goal")?,
        Some(web),
        progress,
    )?)
}

pub(super) fn approved_web_replay(
    obj: &Map<String, Value>,
    progress: &RunProgress,
) -> Result<Value, String> {
    if obj.get("confirmed").and_then(Value::as_bool) != Some(true) {
        return Err("Explicitly authorize the synthetic WEB-FORM-001 replay.".into());
    }
    to_val(run_approved_web_replay(progress)?)
}

pub(super) fn evaluate_outcomes(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let input: types::OutcomeSummaryInput = serde_json::from_value(Value::Object(obj.clone()))
        .map_err(|e| format!("invalid outcome payload: {e}"))?;
    to_val(policy::summarize(&input).map_err(|e| e.to_string())?)
}

pub(super) fn monitor_start(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    to_val(observability::monitor_start(str_opt(obj, "run_id"))?)
}

pub(super) fn logs_read(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let stream = req_str(obj, "stream")?;
    let cursor = obj.get("cursor").and_then(Value::as_u64).unwrap_or(0);
    let max_lines = obj.get("max_lines").and_then(Value::as_u64).unwrap_or(50) as usize;
    to_val(observability::logs_read(
        str_opt(obj, "run_id"),
        stream,
        cursor,
        max_lines,
        str_opt(obj, "level"),
    )?)
}

pub(super) fn process_status(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    to_val(observability::process_status(str_opt(obj, "run_id"))?)
}

pub(super) fn health_read(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    to_val(observability::health_read(
        str_opt(obj, "run_id"),
        obj.get("timeout_ms").and_then(Value::as_u64),
    )?)
}

pub(super) fn incidents_read(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    to_val(observability::incidents_read(str_opt(obj, "run_id"))?)
}

pub(super) fn trace_read(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    to_val(observability::trace_read(
        str_opt(obj, "run_id"),
        str_opt(obj, "step_id"),
    )?)
}

pub(super) fn monitor_stop(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    to_val(observability::monitor_stop(req_str(obj, "monitor_id")?)?)
}

pub(super) fn gitops_function_diff(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let (_, repo_dir) = resolve_named_repo_dir(str_opt(obj, "repo"))?;
    let base = str_opt(obj, "base_rev").unwrap_or("HEAD~1");
    let head = str_opt(obj, "head_rev").unwrap_or("HEAD");
    to_val(gitops::func_diff::compare_repo_functions(
        &repo_dir, base, head,
    )?)
}

pub(super) fn gitops_impact_test_plan(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let (_, repo_dir) = resolve_named_repo_dir(str_opt(obj, "repo"))?;
    let base = str_opt(obj, "base_rev").unwrap_or("HEAD~1");
    let head = str_opt(obj, "head_rev").unwrap_or("HEAD");
    let diff = gitops::func_diff::compare_repo_functions(&repo_dir, base, head)?;
    let plan = gitops::func_diff::plan_impacted_qa(&repo_dir, &diff)?;
    Ok(json!({ "diff_summary": diff.summary, "impact_plan": plan }))
}

pub(super) fn co_changed(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let (_, repo_dir) = resolve_named_repo_dir(str_opt(obj, "repo"))?;
    let path = req_str(obj, "path")?;
    let max_commits = obj.get("max_commits").and_then(Value::as_u64).unwrap_or(60) as usize;
    let limit = obj.get("limit").and_then(Value::as_u64).unwrap_or(15) as usize;
    to_val(gitops::trajectory::compute_co_changes(
        &repo_dir,
        path,
        max_commits,
        limit,
    )?)
}

pub(super) fn qe_commit_trajectory(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let (_, repo_dir) = resolve_named_repo_dir(str_opt(obj, "repo"))?;
    let max_commits = obj.get("max_commits").and_then(Value::as_u64).unwrap_or(40) as usize;
    to_val(gitops::trajectory::analyze_commit_trajectory(
        &repo_dir,
        max_commits,
    )?)
}

pub(super) fn pr_readiness_report(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let (_, repo_dir) = resolve_named_repo_dir(str_opt(obj, "repo"))?;
    let base = str_opt(obj, "base_rev").unwrap_or("HEAD~1");
    let head = str_opt(obj, "head_rev").unwrap_or("HEAD");
    to_val(gitops::trajectory::build_pr_readiness(
        &repo_dir, base, head,
    )?)
}

pub(super) fn cdp_dom_ax_snapshot(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let timeout = obj
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(browser::DEFAULT_BROWSER_TIMEOUT_MS);
    if let Some(url) = obj
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        crate::workspace::profile::validate_loopback_http_url(url)?;
        return to_val(browser::dom::run_browser_inspect_for_url(
            url,
            std::time::Duration::from_millis(timeout),
            None,
        )?);
    }
    to_val(browser::dom::run_browser_inspect(timeout, None)?)
}

pub(super) fn cdp_style_contrast_audit(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let timeout = obj
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(browser::DEFAULT_BROWSER_TIMEOUT_MS);
    if let Some(url) = obj
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        crate::workspace::profile::validate_loopback_http_url(url)?;
        return to_val(design::run_browser_design_review_for_url(
            url,
            timeout,
            crate::ai::AiRunMode::Disabled,
            None,
        )?);
    }
    to_val(design::run_browser_design_review(
        timeout,
        crate::ai::AiRunMode::Disabled,
        None,
    )?)
}

pub(super) fn qa_visual_diff(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let base = Path::new(req_str(obj, "baseline_path")?);
    let curr = Path::new(req_str(obj, "current_path")?);
    let mut opts = visual_diff::VisualDiffOptions::default();
    if let Some(th) = obj.get("threshold_pct").and_then(Value::as_f64) {
        opts.fail_threshold_pct = th;
    }
    to_val(visual_diff::compare_png_files(base, curr, &opts)?)
}

pub(super) fn uia_desktop_contracts(
    _obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    to_val(windows::validate_bidirectional_contracts()?)
}

pub(super) fn uia_desktop_smoke(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let target = match req_str(obj, "target")? {
        "winforms" => windows::WinTargetKind::Winforms,
        "wpf" => windows::WinTargetKind::Wpf,
        other => return Err(format!("unsupported UIA target '{other}'")),
    };
    to_val(windows::run_windows_smoke(
        target,
        windows::WinBuildConfig::Debug,
        windows::DEFAULT_WINDOWS_TIMEOUT_MS,
    )?)
}

pub(super) fn qe_arch_boundaries(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let (_, dir) = resolve_named_repo_dir(str_opt(obj, "target"))?;
    to_val(qe::check_arch_boundaries(&dir)?)
}

pub(super) fn qe_code_quality(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let (_, dir) = resolve_named_repo_dir(str_opt(obj, "target"))?;
    to_val(qe::scan_repo_code_quality(&dir)?)
}

pub(super) fn qe_recommend_constraint(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let input = qe::ConstraintInput {
        defect_summary: req_str(obj, "defect_summary")?.to_string(),
        affected_paths: Vec::new(),
        can_encode_in_type_or_api: obj
            .get("can_encode_in_type_or_api")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        syntactically_detectable: obj
            .get("syntactically_detectable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        business_or_workflow_postcondition: obj
            .get("business_or_workflow_postcondition")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        recurrence_count: obj
            .get("recurrence_count")
            .and_then(Value::as_u64)
            .unwrap_or(1) as usize,
    };
    to_val(qe::recommend_durable_constraint(&input))
}

pub(super) fn qa_security_probes(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let base_url = req_str(obj, "base_url")?;
    to_val(sec_api::audit_http_security_headers(base_url)?)
}

pub(super) fn sec_git_secret_scan(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let (_, dir) = resolve_named_repo_dir(str_opt(obj, "repo"))?;
    let max_commits = obj.get("max_commits").and_then(Value::as_u64).unwrap_or(20) as usize;
    let secrets = sec_api::scan_git_history_secrets(&dir, max_commits)?;
    let lockfiles = sec_api::audit_repo_lockfiles(&dir)?;
    Ok(json!({ "git_secrets": secrets, "lockfiles": lockfiles }))
}

pub(super) fn oracle_business_verify(
    _obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    to_val(business_oracle::verify()?)
}

pub(super) fn oracle_backend_logs_scan(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let path = Path::new(req_str(obj, "path")?);
    let hint = match str_opt(obj, "framework") {
        Some(f) => backend_logs::BackendFramework::parse_hint(f)?,
        None => None,
    };
    to_val(backend_logs::scan_backend_logs(
        path,
        hint,
        str_opt(obj, "request_id"),
    )?)
}

pub(super) fn oracle_audit_log_verify(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let path = Path::new(req_str(obj, "path")?);
    let exp = backend_logs::audit::AuditExpectation {
        action: req_str(obj, "action")?.to_string(),
        actor: req_str(obj, "actor")?.to_string(),
        resource_id: req_str(obj, "resource_id")?.to_string(),
        request_id: str_opt(obj, "request_id").map(str::to_string),
        allowed_statuses: Vec::new(),
    };
    to_val(backend_logs::audit::verify_audit_log(path, &[exp])?)
}

pub(super) fn qa_bug_sheet(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let severity = match str_opt(obj, "severity") {
        Some("critical") => Some(defects::DefectSeverity::Critical),
        Some("high") => Some(defects::DefectSeverity::High),
        Some("medium") => Some(defects::DefectSeverity::Medium),
        Some("low") => Some(defects::DefectSeverity::Low),
        _ => None,
    };
    let status = match str_opt(obj, "status") {
        Some("open") => Some(defects::DefectStatus::Open),
        Some("triaged") => Some(defects::DefectStatus::Triaged),
        Some("notified") => Some(defects::DefectStatus::Notified),
        Some("fixed") => Some(defects::DefectStatus::Fixed),
        Some("resolved") => Some(defects::DefectStatus::Resolved),
        Some("false_positive") => Some(defects::DefectStatus::FalsePositive),
        _ => None,
    };
    let filter = defects::DefectFilter {
        severity,
        status,
        agent_source: None,
        query: None,
    };
    let sheet = defects::build_bug_sheet(&filter)?;
    let items = defects::list_defects(&filter)?;
    Ok(json!({ "count": items.len(), "bug_sheet": sheet }))
}

pub(super) fn notify_external_webhook(
    _obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    Err(connectors::REFUSED_UNCONFIRMED_ERR.to_string())
}

pub(super) fn list_rules(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let ws = str_opt(obj, "workspace").unwrap_or(qa_catalog::DEFAULT_WORKSPACE);
    to_val(qa_catalog::rules(ws)?)
}

pub(super) fn repo_library_scan(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let (repo_id, dir) = resolve_named_repo_dir(str_opt(obj, "repo"))?;
    let branch = str_opt(obj, "branch").unwrap_or("HEAD");
    let snap = repo_library::scan_branch_snapshot(&dir, &repo_id, branch)?;
    to_val(snap.meta)
}

pub(super) fn search_knowledge(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let query = req_str(obj, "query")?;
    if let Some(snap_id) = str_opt(obj, "snapshot_id") {
        return to_val(repo_library::query_snapshot(snap_id, query, 8)?);
    }
    search_approved_rules(obj)
}

pub(super) fn repo_branch_delta(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let (_, dir) = resolve_named_repo_dir(str_opt(obj, "repo"))?;
    let from_b = req_str(obj, "from_branch")?;
    let to_b = req_str(obj, "to_branch")?;
    to_val(repo_library::compare_branches(&dir, from_b, to_b)?)
}

pub(super) fn list_skills(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    to_val(skills::list_skills(str_opt(obj, "category"))?)
}

pub(super) fn get_skill(
    obj: &Map<String, Value>,
    _progress: &RunProgress,
) -> Result<Value, String> {
    let name = req_str(obj, "name")?;
    match skills::get_skill(name)? {
        Some(doc) => to_val(doc),
        None => Err(format!("skill '{name}' not found")),
    }
}

pub(super) fn support_search_knowledge(obj: &Map<String, Value>) -> Result<Value, (bool, String)> {
    if obj.contains_key("snapshot_id") {
        return Err((
            true,
            "Support knowledge search is limited to approved rules.".into(),
        ));
    }
    search_approved_rules(obj).map_err(|err| (false, err))
}

pub(super) fn support_list_rules(obj: &Map<String, Value>) -> Result<Value, (bool, String)> {
    let workspace = str_opt(obj, "workspace").unwrap_or(qa_catalog::DEFAULT_WORKSPACE);
    qa_catalog::rules(workspace)
        .and_then(|rules| {
            to_val(
                rules
                    .into_iter()
                    .filter(|rule| rule.state == qa_catalog::RuleState::Approved)
                    .collect::<Vec<_>>(),
            )
        })
        .map_err(|err| (false, err))
}

fn search_approved_rules(obj: &Map<String, Value>) -> Result<Value, String> {
    let query = req_str(obj, "query")?;
    let lower = query.to_ascii_lowercase();
    let matched_rules: Vec<_> = qa_catalog::rules(qa_catalog::DEFAULT_WORKSPACE)?
        .into_iter()
        .filter(|rule| {
            rule.state == qa_catalog::RuleState::Approved
                && [&rule.id, &rule.statement, &rule.target]
                    .iter()
                    .any(|field| field.to_ascii_lowercase().contains(&lower))
        })
        .take(8)
        .collect();
    Ok(json!({ "query": query, "matched_rules": matched_rules }))
}

fn run_approved_web_replay(
    progress: &RunProgress,
) -> Result<crate::scenario::ScenarioRunReport, String> {
    use crate::{
        runtime::{self, DevCommand, RunState},
        scenario::{self, ScenarioOp, ScenarioStep},
    };
    progress.phase("Starting the approved web fixture")?;
    let raw = runtime::execute_dev_command(DevCommand::Start {
        profile: runtime::APPROVED_PROFILE_ID.into(),
        timeout_ms: 15_000,
    })
    .map_err(|(_, error)| error)?;
    let state: RunState = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
    let result = (|| {
        progress.phase("Running the approved browser steps and checking assertions")?;
        let mut scenario = scenario::builtin_login_search_scenario(None);
        scenario.steps.insert(
            scenario.steps.len() - 1,
            ScenarioStep {
                id: "mcp_capture".into(),
                required: true,
                timeout_ms: None,
                op: ScenarioOp::Capture,
            },
        );
        scenario::execute_cancellable_fixture(
            &scenario,
            &browser::act::SecretStore::with_synthetic_defaults(),
            progress,
        )
    })();
    let cleanup = runtime::execute_dev_command(DevCommand::Stop {
        run_id: Some(state.run_id),
    })
    .map_err(|(_, error)| error)?;
    let cleanup: RunState = serde_json::from_str(&cleanup).map_err(|error| error.to_string())?;
    if !cleanup.cleanup_confirmed {
        return Err("Fixture cleanup could not be confirmed.".into());
    }
    result
}

fn str_opt<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

fn req_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    str_opt(obj, key)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("missing non-empty string field '{key}'"))
}

fn to_val<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn analysis_is_single_use_and_bound_to_workspace_and_goal() {
        for (workspace, goal, expected) in [
            ("a", "login", "prepared"),
            ("b", "login", "fresh"),
            ("a", "other", "fresh"),
        ] {
            let progress = RunProgress::default();
            *progress.prepared_qa.lock().unwrap() =
                Some(PreparedQa::new("a", "login", "prepared", None));
            let resolve = || {
                resolve_universal_qa_brief(workspace, goal, &progress, |_, _, _| {
                    Ok(json!({"qa_brief":"fresh"}))
                })
                .unwrap()
                .brief
            };
            assert_eq!(resolve(), expected);
            assert_eq!(resolve(), "fresh");
            assert!(
                resolve_universal_qa_brief(workspace, goal, &progress, |_, _, _| Err(
                    "failed".into()
                ))
                .is_err()
            );
        }
    }
}
