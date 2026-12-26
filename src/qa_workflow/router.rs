use super::{QaRequest, planning::PlannerRequest, readiness::TargetCapabilities};
use crate::run_progress::RunProgress;
use serde::{Deserialize, Serialize};

const ROUTER_SYSTEM_PROMPT: &str = include_str!("../../prompts/agent/router.md");

const ALLOWED_ANALYST_TOOLS: &[&str] = &[
    "project_plan_cases",
    "project_crawl",
    "project_explain_source",
    "project_review_source",
    "project_review_trace",
    "search_knowledge",
    "list_rules",
    "list_skills",
    "get_skill",
    "repo_library_scan",
    "repo_branch_delta",
    "gitops_function_diff",
    "gitops_impact_test_plan",
    "co_changed",
    "qe_commit_trajectory",
    "pr_readiness_report",
    "project_compare_revisions",
    "sec_git_secret_scan",
    "qe_arch_boundaries",
    "qe_code_quality",
    "qe_recommend_constraint",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    WebQa,
    DesktopQa,
    SourceAnalysis,
    CaseDraft,
    ChangeImpact,
    Maintenance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    BrowserAgent,
    PageReview,
    CrawlUi,
    ApprovedReplay,
    DeterministicBackend,
    Desktop,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouterDecision {
    pub task_kind: TaskKind,
    pub execution_mode: ExecutionMode,
    pub needs_analyst_tools: Vec<String>,
    pub needs_observability: bool,
    pub needs_verifier_oracles: bool,
    pub needs_ui_review: bool,
    pub requires_writes: bool,
    pub rationale: String,
}

impl RouterDecision {
    pub fn validate(&mut self, req: &QaRequest, caps: &TargetCapabilities) -> Result<(), String> {
        for tool in &self.needs_analyst_tools {
            if !ALLOWED_ANALYST_TOOLS.contains(&tool.as_str()) {
                return Err(format!("Router selected unknown analyst tool '{tool}'."));
            }
        }
        if self.execution_mode == ExecutionMode::Desktop && req.web.is_some() {
            return Err(
                "Router cannot select desktop execution when a web target is supplied.".into(),
            );
        }
        if self.execution_mode == ExecutionMode::Desktop && !caps.desktop.supported {
            return Err(
                "Router selected desktop execution, but desktop is not supported for this target."
                    .into(),
            );
        }
        if self.rationale.trim().is_empty() {
            self.rationale = "Structured router decision.".into();
        } else {
            self.rationale = crate::ai::scrub_secret(&self.rationale, None)
                .chars()
                .take(280)
                .collect();
        }
        Ok(())
    }
}

pub fn route_request(
    req: &QaRequest,
    caps: &TargetCapabilities,
    progress: &RunProgress,
    request_model: PlannerRequest,
) -> Result<RouterDecision, String> {
    if progress.requires_local_qa() {
        return Ok(offline_fallback_decision(req, caps));
    }
    let user_prompt = format!(
        "User prompt: {}\nSupplied web target: {}\nCapabilities: web={}, desktop={}, api={}, db={}, runners={}",
        req.prompt,
        req.web.is_some(),
        caps.web.supported,
        caps.desktop.supported,
        caps.backend_api.supported,
        caps.database.supported,
        caps.existing_tests.runners.len()
    );
    let (_, raw) = request_model(
        &user_prompt,
        ROUTER_SYSTEM_PROMPT,
        "Routing QA request",
        progress,
    )?;
    let payload = crate::workspace::extract_json_payload(&raw);
    let mut decision: RouterDecision =
        serde_json::from_str(payload).map_err(|e| format!("Router returned invalid JSON: {e}"))?;
    decision.validate(req, caps)?;
    Ok(decision)
}

fn offline_fallback_decision(req: &QaRequest, caps: &TargetCapabilities) -> RouterDecision {
    let execution_mode = if req.web.is_some() || caps.web.supported {
        ExecutionMode::BrowserAgent
    } else if caps.desktop.supported {
        ExecutionMode::Desktop
    } else if caps.backend_api.supported || caps.database.supported {
        ExecutionMode::DeterministicBackend
    } else {
        ExecutionMode::None
    };
    let task_kind = match execution_mode {
        ExecutionMode::Desktop => TaskKind::DesktopQa,
        ExecutionMode::None => TaskKind::SourceAnalysis,
        _ => TaskKind::WebQa,
    };
    RouterDecision {
        task_kind,
        execution_mode,
        needs_analyst_tools: vec!["project_plan_cases".into()],
        needs_observability: execution_mode != ExecutionMode::None,
        needs_verifier_oracles: execution_mode != ExecutionMode::None,
        needs_ui_review: false,
        requires_writes: req
            .web
            .as_ref()
            .is_some_and(|w| w.get("allow_writes").and_then(|v| v.as_bool()) == Some(true)),
        rationale: "Offline local-QA fallback routing from discovered target capabilities.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn router_decision_rejects_unknown_tools_and_invalid_desktop_web_combo() {
        let req = QaRequest {
            workspace_id: "ws".into(),
            prompt: "test login".into(),
            web: Some(json!({"url": "http://127.0.0.1:4173/"})),
            base: None,
            head: None,
            history: vec![],
        };
        let caps = crate::qa_workflow::readiness::assess_workspace_capabilities(
            "ws",
            std::path::Path::new("."),
        );
        let mut bad_tool = RouterDecision {
            task_kind: TaskKind::WebQa,
            execution_mode: ExecutionMode::BrowserAgent,
            needs_analyst_tools: vec!["rm_rf_tool".into()],
            needs_observability: true,
            needs_verifier_oracles: true,
            needs_ui_review: false,
            requires_writes: false,
            rationale: "test".into(),
        };
        assert!(bad_tool.validate(&req, &caps).is_err());

        let mut bad_desktop = RouterDecision {
            task_kind: TaskKind::DesktopQa,
            execution_mode: ExecutionMode::Desktop,
            needs_analyst_tools: vec![],
            needs_observability: false,
            needs_verifier_oracles: false,
            needs_ui_review: false,
            requires_writes: false,
            rationale: "test".into(),
        };
        assert!(bad_desktop.validate(&req, &caps).is_err());
    }
}
