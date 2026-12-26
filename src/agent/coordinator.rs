//! Studio advisory routing and in-process tool dispatch.

use super::{
    AgentSession, AgentTurnResult, AutoApproveReadOnly, ToolTraceEntry,
    provider::{MultiProviderClient, ProviderAdapter, ProviderConfig},
    specialists::OrchestrationPlan,
    tools::ToolRegistry,
};
use serde_json::{Value, json};

const ADVISORY_TOOLS: &[&str] = &[
    "gitops_function_diff",
    "qe_arch_boundaries",
    "sec_git_secret_scan",
    "search_knowledge",
];

pub fn run_advisory(
    plan: &OrchestrationPlan,
    config: ProviderConfig,
) -> Result<AgentTurnResult, String> {
    let is_local = config.provider.is_local();
    run_with_provider(
        plan,
        MultiProviderClient::new(config).without_acp_mcp(),
        is_local,
    )
}

fn run_with_provider(
    plan: &OrchestrationPlan,
    provider: impl ProviderAdapter,
    is_local: bool,
) -> Result<AgentTurnResult, String> {
    let mut plan = plan.clone();
    plan.filtered_tools
        .retain(|tool| is_local && ADVISORY_TOOLS.contains(&tool.name.as_str()));
    AgentSession::new(provider, is_local)
        .with_orchestration_plan(&plan)
        .run_turn(&plan.cleaned_prompt, &mut AutoApproveReadOnly)
}

/// The conversation host supplies the workspace. Neither the provider nor
/// the library tool can select it or opt into external retrieval.
pub(crate) fn lookup_workspace_reports(
    workspace: &str,
    query: &str,
    progress: &crate::run_progress::RunProgress,
) -> Result<Option<Vec<crate::workspace::report_knowledge::ReportHit>>, String> {
    progress.check()?;
    crate::workspace::report_knowledge::lookup_current(workspace, query)
}

pub fn run_library_lookup(plan: &OrchestrationPlan) -> Option<Result<AgentTurnResult, String>> {
    if plan.slash_command.as_deref() != Some("/library") {
        return None;
    }
    Some(lookup_library(&plan.cleaned_prompt))
}

fn lookup_library(query: &str) -> Result<AgentTurnResult, String> {
    let tool_name = "search_knowledge";
    if query.eq_ignore_ascii_case("/library") {
        return Err("Enter a search term after /library.".into());
    }
    let arguments = json!({ "query": query });
    ToolRegistry::validate_args(tool_name, &arguments)
        .map_err(|error| super::tools::sanitize_tool_error(&error))?;
    let evidence: Value = crate::mcp_tools::call_tool(
        crate::mcp_tools::McpGroup::Knowledge,
        crate::mcp_tools::McpScope::Qa,
        tool_name,
        &arguments,
    )
    .map_err(|(_, error)| super::tools::sanitize_tool_error(&error))?;
    let reply = match evidence.get("summary").and_then(Value::as_str) {
        Some(summary) => summary.to_owned(),
        None => {
            let rules = evidence["matched_rules"]
                .as_array()
                .ok_or("Knowledge lookup returned an unexpected result.")?;
            if rules.is_empty() {
                "No matching approved QA rules found.".into()
            } else {
                rules
                    .iter()
                    .filter_map(|rule| {
                        Some(format!(
                            "- **{}** {} ({})",
                            rule["id"].as_str()?,
                            rule["statement"].as_str()?,
                            rule["locator"].as_str()?
                        ))
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
    };
    Ok(AgentTurnResult {
        partial: None,
        failure: None,
        reply,
        steps_taken: 1,
        tool_trace: vec![ToolTraceEntry {
            call_id: "library".into(),
            status: super::Outcome::evidence(&evidence),
            tool_name: tool_name.into(),
            arguments: Value::Null,
            approved: true,
            ok: true,
            summary: "Read local knowledge.".into(),
        }],
        budget: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{
        AgentTools,
        provider::{ChatMessage, ProviderResponse, ToolCall, ToolDefinition},
        specialists::route_prompt_at,
    };
    use std::path::Path;

    fn plan(prompt: &str) -> OrchestrationPlan {
        route_prompt_at(
            prompt,
            None,
            Path::new("skills"),
            Path::new(".qa-data/skills"),
        )
    }

    #[test]
    fn library_lookup_returns_local_evidence_without_a_provider() {
        let result = run_library_lookup(&plan("/library INV-01"))
            .unwrap()
            .unwrap();
        assert_eq!(result.budget.calls_made, 0);
        assert!(!result.reply.is_empty());
        assert_eq!(result.tool_trace[0].tool_name, "search_knowledge");
        assert!(result.tool_trace[0].ok);
        assert!(run_library_lookup(&plan("/library")).unwrap().is_err());
    }

    struct AdvisoryProvider {
        local: bool,
    }

    impl ProviderAdapter for AdvisoryProvider {
        fn complete(
            &self,
            _system_prompt: &str,
            messages: &[ChatMessage],
            tools: &[ToolDefinition],
            _data_class: &str,
        ) -> Result<ProviderResponse, String> {
            assert_eq!(
                tools.iter().any(|tool| tool.name == "search_knowledge"),
                self.local
            );
            assert!(
                tools
                    .iter()
                    .all(|tool| tool.read_only && !tool.requires_approval)
            );
            if !self.local {
                assert!(tools.is_empty());
            }
            let mut response = ProviderResponse {
                text: String::new(),
                tool_calls: Vec::new(),
                usage: Default::default(),
                finish_reason: None,
            };
            if messages.len() == 1 {
                response.tool_calls.push(ToolCall::new(
                    "lookup".into(),
                    "search_knowledge".into(),
                    json!({"query": "invoice-fixture"}),
                ));
            } else if messages.len() == 3 {
                response.tool_calls.push(ToolCall::new(
                    "outside-route".into(),
                    "browser_inspect".into(),
                    json!({}),
                ));
            } else {
                response.text = "Finished.".into();
            }
            Ok(response)
        }
    }

    #[test]
    fn direct_advisory_dispatch_enforces_route_and_local_evidence_scope() {
        let plan = plan("@qe Find the invoice rules");
        for local in [true, false] {
            let result = run_with_provider(&plan, AdvisoryProvider { local }, local).unwrap();
            assert_eq!(result.tool_trace.len(), 2);
            assert_eq!(result.tool_trace[0].ok, local);
            assert!(!result.tool_trace[1].approved);
        }
    }

    #[test]
    fn supplied_tool_backend_controls_validation_and_execution() {
        struct TestTools;

        impl AgentTools for TestTools {
            fn definitions(&self) -> Vec<ToolDefinition> {
                ToolRegistry::find("search_knowledge").into_iter().collect()
            }

            fn validate(&self, name: &str, arguments: &Value) -> Result<(), String> {
                assert_eq!(name, "search_knowledge");
                assert_eq!(arguments, &json!({"query": "invoice-fixture"}));
                Ok(())
            }

            fn execute(&self, name: &str, _arguments: &Value) -> Result<String, String> {
                assert_eq!(name, "search_knowledge");
                Ok("Result from the supplied backend.".into())
            }
        }

        let mut session =
            AgentSession::with_tools(AdvisoryProvider { local: true }, true, TestTools);
        let turn = session
            .run_turn("Find invoice rules", &mut AutoApproveReadOnly)
            .unwrap();
        assert_eq!(
            turn.tool_trace[0].summary,
            "Result from the supplied backend."
        );
        assert!(!turn.tool_trace[1].approved);
    }
}
