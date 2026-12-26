use super::config::ToolDecisionLog;
use crate::{mcp_tools, run_progress::RunProgress};
use serde_json::{Value, json};

/// Pure Rust Analyst node: dispatches only the tools requested by `RouterDecision`
/// (beyond `project_plan_cases`) and logs `why` for each invocation.
pub fn run(
    tools: &[String],
    workspace_id: &str,
    prompt: &str,
    base: Option<&str>,
    head: Option<&str>,
    progress: &RunProgress,
) -> (Vec<Value>, Vec<ToolDecisionLog>) {
    let mut records = Vec::new();
    let mut decisions = Vec::new();
    for tool in tools {
        if tool == "project_plan_cases" {
            continue;
        }
        let args = json!({
            "workspace_id": workspace_id,
            "question": prompt,
            "query": prompt,
            "base": base.unwrap_or("HEAD~1"),
            "head": head.unwrap_or("HEAD"),
        });
        match mcp_tools::call_tool_with_progress(
            mcp_tools::McpGroup::Full,
            mcp_tools::McpScope::Qa,
            tool,
            &args,
            progress,
        ) {
            Ok(out) => {
                decisions.push(ToolDecisionLog::record(
                    "Analyst",
                    tool.as_str(),
                    "On-demand analyst/knowledge/impact tool requested by Router",
                    "router.needs_analyst_tools",
                    true,
                    "completed",
                ));
                records.push(json!({ "tool": tool, "result": out }));
            }
            Err((_, err)) => {
                decisions.push(ToolDecisionLog::record(
                    "Analyst",
                    tool.as_str(),
                    format!("Attempted analyst tool: {err}"),
                    "router.needs_analyst_tools",
                    true,
                    "unavailable",
                ));
            }
        }
    }
    (records, decisions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyst_skips_project_plan_cases_and_logs_unknown_gracefully() {
        let progress = RunProgress::default();
        let (records, decisions) = run(
            &["project_plan_cases".into(), "list_rules".into()],
            "ws",
            "check rules",
            None,
            None,
            &progress,
        );
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].tool, "list_rules");
        assert!(records.len() <= 1);
    }
}
