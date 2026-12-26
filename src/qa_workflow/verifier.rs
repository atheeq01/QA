use super::{RuntimeCheck, config::ToolDecisionLog, evidence::StepEvidence};
use crate::{mcp_tools, run_progress::RunProgress};
use serde_json::json;

/// Pure Rust Verifier node: invokes independent oracle tools when configured
/// or when runtime evidence requires verification, without weakening verdict rules.
pub(super) fn run(
    needs_oracles: bool,
    evidence: &StepEvidence,
    progress: &RunProgress,
) -> (Vec<RuntimeCheck>, Vec<ToolDecisionLog>) {
    let mut checks = Vec::new();
    let mut decisions = Vec::new();
    if !needs_oracles {
        return (checks, decisions);
    }

    if let Some(logs) = &evidence.backend_logs {
        let http_5xx = logs["http_5xx"].as_u64().unwrap_or(0);
        let panics = logs["panics"].as_u64().unwrap_or(0);
        let unexpected = logs["unexpected_errors"].as_u64().unwrap_or(0);
        let passed = http_5xx == 0 && panics == 0 && unexpected == 0;
        let explicitly_empty = logs["total_events"].as_u64() == Some(0);
        if !(explicitly_empty && passed) {
            decisions.push(ToolDecisionLog::record(
                "Verifier",
                "oracle_backend_logs_scan",
                "Verify backend logs for HTTP 5xx, panics, and unexpected errors",
                "verifier.backend_logs",
                true,
                if passed { "passed" } else { "failed" },
            ));
            checks.push(RuntimeCheck {
                title: "Backend log oracle".into(),
                status: if passed { "passed" } else { "failed" }.into(),
                detail: format!(
                    "http_5xx={http_5xx}, panics={panics}, unexpected_errors={unexpected}"
                ),
                cleanup: false,
                kind: Some("backend_logs".into()),
                target_control: None,
                expected_route: None,
                observed_route: None,
                assertion: Some(json!({"type": "log", "http_5xx": http_5xx, "panics": panics, "unexpected_errors": unexpected})),
            });
        }
    }

    if !checks.is_empty() {
        let tests: Vec<_> = checks
            .iter()
            .map(|c| {
                json!({
                    "name": c.title,
                    "required": true,
                    "status": c.status
                })
            })
            .collect();
        let eval_ok = mcp_tools::call_tool_with_progress(
            mcp_tools::McpGroup::Full,
            mcp_tools::McpScope::Qa,
            "evaluate_outcomes",
            &json!({ "schema_version": 1, "tests": tests }),
            progress,
        )
        .is_ok();
        decisions.push(ToolDecisionLog::record(
            "Verifier",
            "evaluate_outcomes",
            "Aggregate independent oracle checks under strict verdict policy",
            "verifier.aggregate",
            true,
            if eval_ok { "completed" } else { "error" },
        ));
    }

    (checks, decisions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifier_emits_backend_log_oracle_when_logs_present() {
        let progress = RunProgress::default();
        let ev = StepEvidence {
            backend_logs: Some(json!({"http_5xx": 0, "panics": 0, "unexpected_errors": 0})),
            ..Default::default()
        };
        let (checks, decisions) = run(true, &ev, &progress);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].status, "passed");
        assert_eq!(checks[0].kind.as_deref(), Some("backend_logs"));
        assert!(!decisions.is_empty());
    }

    #[test]
    fn verifier_omits_empty_backend_log_oracle_without_errors_and_preserves_errors_and_nonempty() {
        let progress = RunProgress::default();

        let empty_clean = StepEvidence {
            backend_logs: Some(
                json!({"total_events": 0, "http_5xx": 0, "panics": 0, "unexpected_errors": 0}),
            ),
            ..Default::default()
        };
        let (checks, decisions) = run(true, &empty_clean, &progress);
        assert!(checks.is_empty());
        assert!(decisions.is_empty());

        let empty_with_error = StepEvidence {
            backend_logs: Some(
                json!({"total_events": 0, "http_5xx": 1, "panics": 0, "unexpected_errors": 0}),
            ),
            ..Default::default()
        };
        let (checks, decisions) = run(true, &empty_with_error, &progress);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].status, "failed");
        assert!(!decisions.is_empty());

        let nonempty_clean = StepEvidence {
            backend_logs: Some(
                json!({"total_events": 3, "http_5xx": 0, "panics": 0, "unexpected_errors": 0}),
            ),
            ..Default::default()
        };
        let (checks, decisions) = run(true, &nonempty_clean, &progress);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].status, "passed");
        assert!(!decisions.is_empty());
    }
}
