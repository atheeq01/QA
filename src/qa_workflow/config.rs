use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Configurable execution bounds for the unified QA agent graph.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GraphConfig {
    pub max_steps: usize,
    pub max_retries: usize,
    pub max_replans: usize,
    pub max_llm_calls: u32,
    pub max_duration_secs: u64,
}

impl Default for GraphConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

impl GraphConfig {
    pub fn from_env() -> Self {
        Self::for_run(false)
    }

    pub(super) fn for_run(adaptive_browser: bool) -> Self {
        // Browser turns share a single wall clock across planning and execution.
        let default_secs = if adaptive_browser {
            crate::dynamic_runner::runtime_limit().as_secs()
        } else {
            180
        };
        Self {
            max_steps: env_usize("QA_GRAPH_MAX_STEPS", 16, 1, 40),
            max_retries: env_usize("QA_GRAPH_MAX_RETRIES", 4, 1, 12),
            max_replans: env_usize("QA_GRAPH_MAX_REPLANS", 2, 0, 5),
            max_llm_calls: env_u32("QA_GRAPH_MAX_LLM_CALLS", 24, 1, 60),
            max_duration_secs: env_u64("QA_GRAPH_MAX_DURATION_SECS", default_secs, 15, 600),
        }
    }

    pub fn max_duration(&self) -> Duration {
        Duration::from_secs(self.max_duration_secs)
    }
}

fn env_usize(key: &str, default: usize, min: usize, max: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(default)
        .clamp(min, max)
}

fn env_u32(key: &str, default: u32, min: u32, max: u32) -> u32 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(default)
        .clamp(min, max)
}

fn env_u64(key: &str, default: u64, min: u64, max: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(default)
        .clamp(min, max)
}

/// Structured audit record for every tool invocation in the agent graph.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolDecisionLog {
    pub node: String,
    pub tool: String,
    pub why: String,
    pub triggered_by: String,
    pub approved: bool,
    pub status: String,
}

impl ToolDecisionLog {
    pub fn record(
        node: impl Into<String>,
        tool: impl Into<String>,
        why: impl Into<String>,
        triggered_by: impl Into<String>,
        approved: bool,
        status: impl Into<String>,
    ) -> Self {
        let entry = Self {
            node: node.into(),
            tool: tool.into(),
            why: why.into(),
            triggered_by: triggered_by.into(),
            approved,
            status: status.into(),
        };
        crate::studio_log::log(
            "GRAPH_TOOL",
            format!(
                "node={} tool={} approved={} status={} triggered_by={} why={}",
                entry.node,
                entry.tool,
                entry.approved,
                entry.status,
                entry.triggered_by,
                crate::studio_log::summarize_text(&entry.why, 120)
            ),
        );
        entry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_config_defaults_are_within_safe_bounds() {
        let cfg = GraphConfig::default();
        assert!((1..=40).contains(&cfg.max_steps));
        assert!((1..=12).contains(&cfg.max_retries));
        assert!((0..=5).contains(&cfg.max_replans));
        assert!((1..=60).contains(&cfg.max_llm_calls));
        assert!((15..=600).contains(&cfg.max_duration_secs));
    }
}
