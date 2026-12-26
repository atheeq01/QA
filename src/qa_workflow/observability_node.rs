use super::config::ToolDecisionLog;
use crate::{mcp_tools, run_progress::RunProgress};
use serde_json::{Value, json};

/// Pure Rust lifecycle guard for the Observability node.
/// Guarantees `monitor_stop` is called when `monitor_start` succeeded.
pub struct ObservabilityGuard<'a> {
    progress: &'a RunProgress,
    run_id: Option<String>,
    monitor_id: Option<String>,
    decisions: Vec<ToolDecisionLog>,
}

impl<'a> ObservabilityGuard<'a> {
    pub fn start(enabled: bool, workspace_id: &str, progress: &'a RunProgress) -> Self {
        let mut decisions = Vec::new();
        let mut run_id = None;
        let mut monitor_id = None;
        if enabled {
            let args = json!({ "workspace_id": workspace_id });
            match mcp_tools::call_tool_with_progress(
                mcp_tools::McpGroup::Full,
                mcp_tools::McpScope::Qa,
                "monitor_start",
                &args,
                progress,
            ) {
                Ok(out) => {
                    run_id = out.get("run_id").and_then(Value::as_str).map(str::to_owned);
                    monitor_id = out
                        .get("monitor_id")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    decisions.push(ToolDecisionLog::record(
                        "Observability",
                        "monitor_start",
                        "Start runtime telemetry monitor before executor steps",
                        "router.needs_observability",
                        true,
                        "completed",
                    ));
                }
                Err((_, err)) => {
                    decisions.push(ToolDecisionLog::record(
                        "Observability",
                        "monitor_start",
                        format!("Attempted to start monitor: {err}"),
                        "router.needs_observability",
                        true,
                        "unavailable",
                    ));
                }
            }
        }
        Self {
            progress,
            run_id,
            monitor_id,
            decisions,
        }
    }

    pub fn collect_and_stop(mut self) -> (Option<Value>, Vec<ToolDecisionLog>) {
        let mut telemetry = None;
        if let Some(id) = self.run_id.as_deref() {
            let args = json!({ "run_id": id });
            let incidents = mcp_tools::call_tool_with_progress(
                mcp_tools::McpGroup::Full,
                mcp_tools::McpScope::Qa,
                "incidents_read",
                &args,
                self.progress,
            )
            .ok();
            self.decisions.push(ToolDecisionLog::record(
                "Observability",
                "incidents_read",
                "Collect runtime incidents after executor steps",
                "observability.collect",
                true,
                if incidents.is_some() {
                    "completed"
                } else {
                    "unavailable"
                },
            ));
            telemetry = incidents;
        }
        self.stop_inner();
        let decisions = std::mem::take(&mut self.decisions);
        (telemetry, decisions)
    }

    fn stop_inner(&mut self) {
        self.run_id.take();
        if let Some(id) = self.monitor_id.take() {
            let args = json!({ "monitor_id": id });
            let ok = mcp_tools::call_tool_with_progress(
                mcp_tools::McpGroup::Full,
                mcp_tools::McpScope::Qa,
                "monitor_stop",
                &args,
                self.progress,
            )
            .is_ok();
            self.decisions.push(ToolDecisionLog::record(
                "Observability",
                "monitor_stop",
                "Stop runtime telemetry monitor on exit",
                "observability.cleanup",
                true,
                if ok { "completed" } else { "error" },
            ));
        }
    }
}

impl Drop for ObservabilityGuard<'_> {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observability_guard_disabled_is_noop() {
        let progress = RunProgress::default();
        let guard = ObservabilityGuard::start(false, "ws", &progress);
        let (telemetry, decisions) = guard.collect_and_stop();
        assert!(telemetry.is_none());
        assert!(decisions.is_empty());
    }

    #[test]
    fn monitor_start_accepts_workspace_id_without_unknown_property_error() {
        let progress = RunProgress::default();
        let res = mcp_tools::call_tool_with_progress(
            mcp_tools::McpGroup::Full,
            mcp_tools::McpScope::Qa,
            "monitor_start",
            &json!({ "workspace_id": "ws-1" }),
            &progress,
        );
        if let Err((_, err)) = res {
            assert!(
                !err.contains("unknown property"),
                "monitor_start should accept workspace_id, got: {err}"
            );
        }
    }
}
