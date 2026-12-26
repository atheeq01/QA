use super::{QaStepResult, planning::PlannerRequest};
use crate::run_progress::RunProgress;
use serde::{Deserialize, Serialize};

const FAILURE_ANALYST_PROMPT: &str = include_str!("../../prompts/agent/failure_analyst.md");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootCauseClass {
    Environment,
    LocatorStale,
    MissingPrecondition,
    ProductDefect,
    OutOfScope,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailureAnalysis {
    pub root_cause_class: RootCauseClass,
    pub should_replan: bool,
    pub suggested_adjustments: Vec<String>,
    pub rationale: String,
}

impl FailureAnalysis {
    pub fn validate(&mut self, replans_used: usize, max_replans: usize) {
        if replans_used >= max_replans
            || matches!(
                self.root_cause_class,
                RootCauseClass::ProductDefect | RootCauseClass::OutOfScope
            )
        {
            self.should_replan = false;
        }
        self.rationale = crate::ai::scrub_secret(&self.rationale, None)
            .chars()
            .take(280)
            .collect();
    }
}

pub(super) fn analyze_failure(
    step: &QaStepResult,
    replans_used: usize,
    max_replans: usize,
    progress: &RunProgress,
    request_model: PlannerRequest,
) -> Option<FailureAnalysis> {
    if replans_used >= max_replans
        || step.summary.contains("did not pass readiness checks")
        || step.summary.contains("loopback port")
        || step.summary.contains("No launch command")
    {
        return None;
    }
    let prompt = format!(
        "Failed step: {}\nTool: {:?}\nStatus: {}\nSummary: {}\nReplans used: {}/{}",
        step.title, step.tool, step.status, step.summary, replans_used, max_replans
    );
    let (_, raw) = request_model(
        &prompt,
        FAILURE_ANALYST_PROMPT,
        "Analyzing failed step for bounded replan",
        progress,
    )
    .ok()?;
    let payload = crate::workspace::extract_json_payload(&raw);
    let mut analysis: FailureAnalysis = serde_json::from_str(payload).ok()?;
    analysis.validate(replans_used, max_replans);
    Some(analysis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_analysis_never_replans_on_product_defect_or_exhausted_budget() {
        let mut defect = FailureAnalysis {
            root_cause_class: RootCauseClass::ProductDefect,
            should_replan: true,
            suggested_adjustments: vec!["retry".into()],
            rationale: "500 error".into(),
        };
        defect.validate(0, 2);
        assert!(!defect.should_replan);

        let mut exhausted = FailureAnalysis {
            root_cause_class: RootCauseClass::LocatorStale,
            should_replan: true,
            suggested_adjustments: vec!["refresh".into()],
            rationale: "stale".into(),
        };
        exhausted.validate(2, 2);
        assert!(!exhausted.should_replan);
    }

    #[test]
    fn analyze_failure_skips_replan_for_readiness_errors() {
        let step = QaStepResult {
            title: "Verify",
            tool: Some("project_run_universal_qa"),
            status: "inconclusive",
            summary: "The selected browser entry point did not pass readiness checks.".into(),
            artifacts: vec![],
            checks: vec![],
        };
        let progress = RunProgress::default();
        fn unreachable_model(
            _: &str,
            _: &str,
            _: &'static str,
            _: &RunProgress,
        ) -> Result<(String, String), String> {
            panic!("model should not be called for readiness failure");
        }
        assert!(analyze_failure(&step, 0, 2, &progress, unreachable_model).is_none());
    }
}
