use crate::workspace::profile::validate_loopback_http_url;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Once-per-run approval scope: bound to a local loopback target, disposable data,
/// and an explicit list of approved tools. Never auto-approves outside this scope.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RunApprovalScope {
    pub target_origin: Option<String>,
    pub disposable_data_only: bool,
    pub allow_writes: bool,
    pub approved_tools: BTreeSet<String>,
}

impl RunApprovalScope {
    pub fn new(
        target_url: Option<&str>,
        disposable_data_only: bool,
        allow_writes: bool,
        tools: impl IntoIterator<Item = String>,
    ) -> Result<Self, String> {
        let target_origin = match target_url.map(str::trim).filter(|u| !u.is_empty()) {
            Some(url) => {
                let (host, port, _) = validate_loopback_http_url(url)?;
                Some(format!("http://{host}:{port}"))
            }
            None => None,
        };
        Ok(Self {
            target_origin,
            disposable_data_only,
            allow_writes,
            approved_tools: tools.into_iter().collect(),
        })
    }

    pub fn validate_tool_call(
        &self,
        tool: &str,
        target_url: Option<&str>,
        is_write: bool,
    ) -> Result<(), String> {
        if !self.disposable_data_only {
            return Err("Run approval requires disposable_data_only=true.".into());
        }
        if !self.approved_tools.contains(tool) {
            return Err(format!("Tool '{tool}' is outside the approved run scope."));
        }
        if is_write && !self.allow_writes {
            return Err(format!(
                "Write tool '{tool}' is denied because allow_writes=false in this run scope."
            ));
        }
        if let Some(url) = target_url.map(str::trim).filter(|u| !u.is_empty()) {
            let (host, port, _) = validate_loopback_http_url(url)?;
            let origin = format!("http://{host}:{port}");
            if let Some(approved) = &self.target_origin
                && approved != &origin
            {
                return Err(format!(
                    "Target '{origin}' is outside the approved loopback origin '{approved}'."
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_approval_enforces_loopback_disposable_and_tool_list() {
        let scope = RunApprovalScope::new(
            Some("http://127.0.0.1:4173/login"),
            true,
            false,
            [
                "project_plan_cases".to_string(),
                "project_run_universal_qa".to_string(),
            ],
        )
        .expect("valid loopback scope");

        assert!(
            scope
                .validate_tool_call("project_plan_cases", None, false)
                .is_ok()
        );
        assert!(
            scope
                .validate_tool_call("approved_web_replay", None, false)
                .is_err()
        );
        assert!(
            scope
                .validate_tool_call(
                    "project_run_universal_qa",
                    Some("http://127.0.0.1:9999/"),
                    false
                )
                .is_err()
        );
        assert!(
            scope
                .validate_tool_call(
                    "project_run_universal_qa",
                    Some("http://127.0.0.1:4173/"),
                    true
                )
                .is_err()
        );
    }
}
