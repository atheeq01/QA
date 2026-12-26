pub mod acp;
pub mod budget;
pub mod coordinator;
pub(crate) mod project_chat;
pub mod provider;
pub mod skills;
pub mod specialists;
pub mod tools;
pub use project_chat::{ChatIntent, chat_intent, chat_intent_with_context};

#[cfg(test)]
mod tests;

use budget::AgentBudget;
use provider::{ChatMessage, ProviderAdapter, ToolCall, ToolDefinition};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, BufRead, Write};
use tools::ToolRegistry;

const DEFAULT_SYSTEM_PROMPT: &str = include_str!("../../prompts/agent/main.md");

pub trait ApprovalHandler {
    fn approve(&mut self, tool: &ToolDefinition, call: &ToolCall) -> bool;
}

/// Supplies the definitions and implementations available to an agent session.
pub trait AgentTools: Send + Sync {
    /// Returns the tool definitions, including their approval requirements.
    fn definitions(&self) -> Vec<ToolDefinition>;

    /// Checks arguments before the agent asks for approval.
    fn validate(&self, name: &str, arguments: &Value) -> Result<(), String>;

    /// Executes a tool after the agent has applied its approval policy.
    fn execute(&self, name: &str, arguments: &Value) -> Result<String, String>;
}

pub struct AutoDenyAll;
impl ApprovalHandler for AutoDenyAll {
    fn approve(&mut self, _tool: &ToolDefinition, _call: &ToolCall) -> bool {
        false
    }
}

pub struct AutoApproveReadOnly;
impl ApprovalHandler for AutoApproveReadOnly {
    fn approve(&mut self, tool: &ToolDefinition, _call: &ToolCall) -> bool {
        tool.read_only && !tool.requires_approval
    }
}

pub struct InteractiveCliApproval;
impl ApprovalHandler for InteractiveCliApproval {
    fn approve(&mut self, tool: &ToolDefinition, call: &ToolCall) -> bool {
        if tool.read_only && !tool.requires_approval {
            return true;
        }
        eprint!(
            "Approve tool '{}' with args {}? [y/N]: ",
            call.name, call.arguments
        );
        let _ = io::stderr().flush();
        let mut line = String::new();
        if io::stdin().lock().read_line(&mut line).is_err() {
            return false;
        }
        matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolTraceEntry {
    pub call_id: String,
    pub status: Outcome,
    pub tool_name: String,
    pub arguments: Value,
    pub approved: bool,
    pub ok: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTurnResult {
    // Desktop IPC must not parse the human-readable CLI reply to separate
    // failure details from approved evidence.
    #[serde(skip)]
    pub partial: Option<PartialReply>,
    pub failure: Option<Outcome>,
    pub reply: String,
    pub steps_taken: usize,
    pub tool_trace: Vec<ToolTraceEntry>,
    pub budget: AgentBudget,
}

#[derive(Debug, Clone)]
pub struct PartialReply {
    pub reason: String,
    pub evidence: Vec<String>,
}

fn public_evidence(name: &str, output: &str) -> String {
    // The knowledge result also echoes the original query. Only return the
    // approved rules, with their source references.
    if name == "search_knowledge" {
        let Ok(value) = serde_json::from_str::<Value>(output) else {
            return String::new();
        };
        return value["matched_rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|rule| {
                Some(crate::run_progress::public_message(&format!(
                    "{} {} ({})",
                    rule["id"].as_str()?,
                    rule["statement"].as_str()?,
                    rule["locator"].as_str()?
                )))
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    crate::run_progress::public_message(output)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Matches,
    Empty,
    MissingIndex,
    Denied,
    Invalid,
    ExecutionError,
    Timeout,
    Cancelled,
    ProviderFailure,
    Limited,
}

impl Outcome {
    fn error(error: &str, fallback: Self) -> Self {
        let lower = error.to_ascii_lowercase();
        if lower.contains("cancel") || lower.contains("request stopped") {
            Self::Cancelled
        } else if lower.contains("timeout")
            || lower.contains("timed out")
            || lower.contains("deadline")
        {
            Self::Timeout
        } else if lower.contains("missing index") || lower.contains("index not found") {
            Self::MissingIndex
        } else if lower.contains("denied") || lower.contains("not permitted") {
            Self::Denied
        } else {
            fallback
        }
    }

    fn evidence(value: &Value) -> Self {
        match value["status"].as_str() {
            Some("missing_index") => return Self::MissingIndex,
            Some("context_limit") => return Self::Limited,
            Some("denied") => return Self::Denied,
            Some("invalid") => return Self::Invalid,
            Some("error" | "failed" | "uncertain") => return Self::ExecutionError,
            Some("empty") => return Self::Empty,
            Some("matches") => return Self::Matches,
            Some("timeout") => return Self::Timeout,
            Some("cancelled") => return Self::Cancelled,
            _ => {}
        }
        let records = value.as_array().or_else(|| {
            ["matched_rules", "matches", "hits", "results", "records"]
                .iter()
                .find_map(|k| value[k].as_array())
        });
        match records {
            Some(rows) if rows.is_empty() => Self::Empty,
            Some(_) => Self::Matches,
            None => Self::Completed,
        }
    }
}

// Registered writes operate on fixed fixtures except for the explicit Windows
// target. Options (timeouts, modes, etc.) must never create a new intent.
fn write_key(call: &ToolCall) -> (String, String) {
    (
        call.name.clone(),
        call.arguments
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase(),
    )
}

pub struct AgentSession<P: ProviderAdapter> {
    provider: P,
    is_local: bool,
    data_class: String,
    system_prompt: String,
    messages: Vec<ChatMessage>,
    tools: Vec<ToolDefinition>,
    tool_backend: Box<dyn AgentTools>,
    budget: AgentBudget,
    max_steps_per_turn: usize,
}

impl<P: ProviderAdapter> AgentSession<P> {
    pub fn new(provider: P, is_local: bool) -> Self {
        Self::with_tools(provider, is_local, ToolRegistry)
    }

    /// Creates a session with an explicitly supplied tool backend.
    pub fn with_tools(
        provider: P,
        is_local: bool,
        tool_backend: impl AgentTools + 'static,
    ) -> Self {
        Self {
            provider,
            is_local,
            data_class: "synthetic".to_string(),
            system_prompt: DEFAULT_SYSTEM_PROMPT.to_string(),
            messages: Vec::new(),
            tools: tool_backend.definitions(),
            tool_backend: Box::new(tool_backend),
            budget: AgentBudget::default(),
            max_steps_per_turn: 8,
        }
    }

    pub fn with_budget(mut self, budget: AgentBudget) -> Self {
        self.budget = budget;
        self
    }

    pub fn with_headless_tools(mut self, allow_read_only: bool) -> Self {
        self.tools
            .retain(|tool| allow_read_only && tool.read_only && !tool.requires_approval);
        if self.tools.is_empty() {
            self.system_prompt = include_str!("../../prompts/agent/tool-free.md").into();
        }
        self
    }

    pub fn with_data_class(mut self, data_class: impl Into<String>) -> Self {
        self.data_class = data_class.into();
        self
    }

    pub(crate) fn with_system_prompt(mut self, prompt: &str) -> Self {
        self.system_prompt = prompt.to_owned();
        self
    }

    pub fn with_orchestration_plan(mut self, plan: &specialists::OrchestrationPlan) -> Self {
        self.system_prompt = plan.system_prompt.clone();
        let available = self.tool_backend.definitions();
        self.tools = plan
            .filtered_tools
            .iter()
            .filter(|requested| requested.read_only && !requested.requires_approval)
            .filter_map(|requested| available.iter().find(|tool| tool.name == requested.name))
            .filter(|tool| tool.read_only && !tool.requires_approval)
            .cloned()
            .collect();
        self
    }

    pub fn messages(&self) -> &[ChatMessage] {
        &self.messages
    }

    pub fn run_turn_with_executor<A, F>(
        &mut self,
        user_input: &str,
        approver: &mut A,
        mut executor: F,
    ) -> Result<AgentTurnResult, String>
    where
        A: ApprovalHandler,
        F: FnMut(&str, &Value) -> Result<String, String>,
    {
        self.run_turn_using(user_input, approver, |_, name, arguments| {
            executor(name, arguments)
        })
    }

    fn run_turn_using<A, F>(
        &mut self,
        user_input: &str,
        approver: &mut A,
        mut executor: F,
    ) -> Result<AgentTurnResult, String>
    where
        A: ApprovalHandler,
        F: FnMut(&dyn AgentTools, &str, &Value) -> Result<String, String>,
    {
        if self.data_class == "project" && self.messages.len() > 24 {
            self.messages.clear();
        }
        self.messages.push(ChatMessage::user(user_input));
        let mut tool_trace: Vec<ToolTraceEntry> = Vec::new();
        let mut writes = std::collections::HashSet::new();
        let mut uncertain = false;
        let mut ids = std::collections::HashSet::new();
        let mut evidence = Vec::new();
        crate::studio_log::log(
            "AGENT",
            format!(
                "turn start data_class={} is_local={} tools={} max_steps={}",
                self.data_class,
                self.is_local,
                self.tools.len(),
                self.max_steps_per_turn
            ),
        );

        for step_idx in 0..self.max_steps_per_turn {
            crate::studio_log::log(
                "AGENT",
                format!("step {}/{}", step_idx + 1, self.max_steps_per_turn),
            );
            self.budget.check_before_call(self.is_local)?;
            let response = self
                .provider
                .complete(
                    &self.system_prompt,
                    &self.messages,
                    &self.tools,
                    &self.data_class,
                )
                .and_then(|response| {
                    self.budget.record_call(response.usage, self.is_local);
                    self.budget.check_response_usage(self.is_local)?;
                    if response.tool_calls.is_empty() && response.text.trim().is_empty() {
                        Err("provider returned no answer or tool calls".to_owned())
                    } else {
                        Ok(response)
                    }
                });
            let resp = match response {
                Ok(response) => response,
                Err(error) if !tool_trace.is_empty() => {
                    let status = if error.contains("HTTP ") {
                        Outcome::ProviderFailure
                    } else {
                        Outcome::error(&error, Outcome::ProviderFailure)
                    };
                    let reason = if let Some(code) = error
                        .split_once("HTTP ")
                        .and_then(|(_, rest)| rest.get(..3))
                        .filter(|code| code.bytes().all(|b| b.is_ascii_digit()))
                    {
                        format!("HTTP {code}")
                    } else if error.contains("no answer") {
                        "no answer or tool calls".into()
                    } else if error.contains("limit") {
                        "context limit".into()
                    } else {
                        format!("{status:?}")
                    };
                    let mut reply = format!("Provider follow-up failed ({reason}).");
                    for trace in &tool_trace {
                        reply.push_str(&format!(
                            "\n{} [{}] {:?}",
                            trace.tool_name, trace.call_id, trace.status
                        ));
                    }
                    if !evidence.is_empty() {
                        reply.push_str("\nLocal tool evidence:\n");
                        reply.push_str(&evidence.join("\n"));
                    }
                    return Ok(AgentTurnResult {
                        partial: Some(PartialReply { reason, evidence }),
                        failure: Some(status),
                        reply,
                        steps_taken: step_idx + 1,
                        tool_trace,
                        budget: self.budget.clone(),
                    });
                }
                Err(error) => return Err(error),
            };
            if resp.tool_calls.len() > 8 {
                return Err("provider response exceeds the limit of eight tool calls".into());
            }

            if resp.tool_calls.is_empty() {
                self.messages
                    .push(ChatMessage::assistant(&resp.text, Vec::new()));
                return Ok(AgentTurnResult {
                    partial: None,
                    failure: None,
                    reply: resp.text,
                    steps_taken: step_idx + 1,
                    tool_trace,
                    budget: self.budget.clone(),
                });
            }

            let mut batch_writes = std::collections::HashSet::new();
            let mut invalid = false;
            for call in &resp.tool_calls {
                provider::validate_id(&call.id)?;
                if !ids.insert(call.id.clone()) {
                    return Err("duplicate tool call ID".into());
                }
                let Some(def) = self.tools.iter().find(|tool| tool.name == call.name) else {
                    invalid = true;
                    continue;
                };
                if !call.arguments.is_object()
                    || self
                        .tool_backend
                        .validate(&call.name, &call.arguments)
                        .is_err()
                {
                    invalid = true;
                } else if !def.read_only {
                    let key = write_key(call);
                    if uncertain || writes.contains(&key) || !batch_writes.insert(key) {
                        invalid = true;
                    }
                }
            }
            self.messages
                .push(ChatMessage::assistant(&resp.text, resp.tool_calls.clone()));
            for call in resp.tool_calls {
                let def = self.tools.iter().find(|tool| tool.name == call.name);
                let (approved, status, content) = if invalid {
                    let reason = "Invalid tool batch: unknown tool, invalid arguments or repeated write. No calls executed.";
                    (false, Outcome::Invalid, reason.into())
                } else if let Some(def) = def
                    && (def.read_only || !uncertain)
                    && approver.approve(def, &call)
                {
                    if !def.read_only {
                        writes.insert(write_key(&call));
                    }
                    let result = executor(self.tool_backend.as_ref(), &call.name, &call.arguments);
                    match result {
                        Ok(out) => {
                            let bounded =
                                tools::bound_output_bytes(out, tools::MAX_TOOL_OUTPUT_BYTES);
                            let status = serde_json::from_str(&bounded)
                                .map_or(Outcome::Completed, |v| Outcome::evidence(&v));
                            if !def.read_only
                                && !matches!(
                                    status,
                                    Outcome::Completed | Outcome::Matches | Outcome::Empty
                                )
                            {
                                uncertain = true;
                            }
                            if def.read_only
                                && matches!(status, Outcome::Completed | Outcome::Matches)
                            {
                                let visible = public_evidence(&call.name, &bounded);
                                if !visible.is_empty() {
                                    evidence
                                        .push(format!("{} [{}] {}", call.name, call.id, visible));
                                }
                            }
                            (true, status, bounded)
                        }
                        Err(error) => {
                            if !def.read_only {
                                uncertain = true;
                            }
                            (
                                true,
                                Outcome::error(&error, Outcome::ExecutionError),
                                format!("error: {}", tools::sanitize_tool_error(&error)),
                            )
                        }
                    }
                } else {
                    (
                        false,
                        Outcome::Denied,
                        "Tool denied by approval policy or uncertain prior write.".into(),
                    )
                };
                tool_trace.push(ToolTraceEntry {
                    call_id: call.id.clone(),
                    tool_name: if def.is_some() {
                        call.name.clone()
                    } else {
                        "unknown".into()
                    },
                    arguments: Value::Null,
                    approved,
                    ok: matches!(
                        status,
                        Outcome::Completed | Outcome::Matches | Outcome::Empty
                    ),
                    status,
                    summary: crate::run_progress::public_message(&content)
                        .chars()
                        .take(200)
                        .collect(),
                });
                let evidence_class = match call.name.as_str() {
                    "business_oracle" => {
                        Some(crate::workspace::privacy::DATABASE_EVIDENCE_DATA_CLASS)
                    }
                    "gitops_function_diff" => Some(crate::workspace::privacy::GIT_DIFF_DATA_CLASS),
                    "backend_logs_scan" | "audit_log_verify" | "incidents_read" => Some("qa_logs"),
                    "sec_git_secret_scan" | "probe_project" => Some("qa_source"),
                    name if name.starts_with("browser_") || name.starts_with("desktop_") => {
                        Some("qa_runtime")
                    }
                    _ => None,
                };
                let model_content = if !self.is_local
                    && evidence_class.is_none_or(|class| !self.provider.allows_data_class(class))
                {
                    "The tool evidence stays local under the current cloud permissions.".into()
                } else {
                    content
                };
                self.messages.push(ChatMessage::tool_result(
                    &call.id,
                    &call.name,
                    model_content,
                ));
            }
        }

        Err(format!(
            "agent turn exceeded max_steps_per_turn ({})",
            self.max_steps_per_turn
        ))
    }

    pub fn run_turn<A: ApprovalHandler>(
        &mut self,
        user_input: &str,
        approver: &mut A,
    ) -> Result<AgentTurnResult, String> {
        self.run_turn_using(user_input, approver, |tools, name, arguments| {
            tools.execute(name, arguments)
        })
    }
}
pub(crate) fn forbids_chat_execution(question: &str) -> bool {
    let lower = question.to_ascii_lowercase().replace('’', "'");
    [
        "do not run",
        "don't run",
        "without running",
        "do not execute",
        "don't execute",
        "without executing",
        "never run",
        "never execute",
        "do not submit",
        "don't submit",
        "do not click",
        "don't click",
        "without clicking",
        "do not test",
        "don't test",
        "do not log",
        "don't log",
        "do not sign",
        "don't sign",
        "do not change",
        "don't change",
        "without changing",
        "without saving",
        "without submitting",
        "dry run",
        "no execution",
        "how to run",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
}
