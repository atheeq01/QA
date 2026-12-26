use super::{QaStepResult, evidence_bundle::ExecutionVerdict, readiness::TargetCapabilities};
use serde_json::{Value, json};
use std::{
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

pub(super) struct ReportEvidence<'a> {
    pub(super) steps: &'a [QaStepResult],
    pub(super) records: &'a [Value],
    pub(super) cases: Option<&'a Value>,
    pub(super) graph_summary: Option<&'a Value>,
    pub(super) backend_logs: Option<&'a Value>,
    pub(super) network_lab: Option<&'a Value>,
    pub(super) console_issues: Option<&'a Value>,
    pub(super) verdict: ExecutionVerdict,
    pub(super) has_independent_oracle: bool,
    pub(super) verdict_reason: Option<&'a str>,
    pub(super) capabilities: &'a TargetCapabilities,
    pub(super) progress: crate::run_progress::ProgressSnapshot,
    pub(super) elapsed_ms: u128,
}

impl ReportEvidence<'_> {
    pub(super) fn save(
        &self,
        root: &Path,
        workspace: &str,
        planner: &str,
        prompt: &str,
        source_revision_at_start: Option<&str>,
    ) -> Result<PathBuf, String> {
        let parent = crate::runtime::resolve_qa_data_subdir("qa-workflows")?;
        fs::create_dir_all(&parent).map_err(|error| error.to_string())?;
        if parent.canonicalize().ok().as_ref() != Some(&parent) {
            return Err("QA report storage is redirected.".into());
        }
        let directory = parent.join(crate::browser::next_browser_run_id());
        fs::create_dir(&directory).map_err(|error| error.to_string())?;
        if let Some(cases) = self.cases {
            crate::cli::write_atomic(
                &directory.join("test-cases.json"),
                &serde_json::to_vec_pretty(&cases).map_err(|e| e.to_string())?,
            )?;
        }
        let markdown = self.render(root, planner, prompt);
        crate::cli::write_atomic_bytes(&directory.join("QA.md"), markdown.as_bytes())?;
        let serialized = serde_json::to_vec_pretty(&json!({
            "workspace_id": workspace,
            "goal": crate::run_progress::public_message(prompt),
            "source_revision_at_start": source_revision_at_start,
            "steps": self.steps,
            "mcp_results": self.records,
            "graph_summary": self.graph_summary,
            "backend_logs": self.backend_logs,
            "network_lab": self.network_lab,
            "console_issues": self.console_issues,
            "verdict": self.verdict.label(),
            "has_independent_oracle": self.has_independent_oracle,
            "verdict_reason": self.verdict_reason,
            "capabilities": self.capabilities,
            "model_usage": {
                "requests": self.progress.model_requests,
                "usage_reports": self.progress.usage_reports,
                "input_tokens": (self.progress.usage_reports > 0).then_some(self.progress.input_tokens),
                "output_tokens": (self.progress.usage_reports > 0).then_some(self.progress.output_tokens),
                "reasoning_tokens": (self.progress.usage_reports > 0).then_some(self.progress.reasoning_tokens),
            },
            "elapsed_ms_before_report_write": self.elapsed_ms
        }))
        .map_err(|e| e.to_string())?;
        crate::cli::write_atomic(&directory.join("mcp-evidence.json"), &serialized)?;
        Ok(directory)
    }

    pub(super) fn render(&self, root: &Path, planner: &str, prompt: &str) -> String {
        let goal = crate::run_progress::public_message(prompt);
        let mut markdown = format!(
            "# QA workflow\n\nProject {}\n\nPlanner {planner}\n\nVerdict {}\n\nRequest\n\n{goal}\n",
            root.display(),
            self.verdict.label()
        );
        let oracle = if planner == "Repository test runner" {
            "Test harness or protocol result"
        } else {
            "Independent backend/DB/network oracle"
        };
        let _ = writeln!(
            markdown,
            "\n## Independent verdict\n\n- Status: {}\n- {oracle}: {}",
            self.verdict.label(),
            if self.has_independent_oracle {
                "yes"
            } else {
                "no"
            }
        );
        if let Some(reason) = self.verdict_reason.filter(|r| !r.trim().is_empty()) {
            let _ = writeln!(markdown, "- Reason: {reason}");
        }
        let _ = writeln!(
            markdown,
            "\n## Target capabilities\n\n- Web: {} ({})\n- Desktop: {} ({})\n- Backend API: {} ({})\n- Database: {} ({})\n- Existing tests: {} ({})\n- Authentication: {} ({})",
            self.capabilities.web.supported,
            self.capabilities.web.detail,
            self.capabilities.desktop.supported,
            self.capabilities.desktop.detail,
            self.capabilities.backend_api.supported,
            self.capabilities.backend_api.detail,
            self.capabilities.database.supported,
            self.capabilities.database.detail,
            self.capabilities.existing_tests.supported,
            self.capabilities.existing_tests.detail,
            self.capabilities.authentication.supported,
            self.capabilities.authentication.detail,
        );
        if !self.capabilities.unsupported_technologies.is_empty() {
            let _ = writeln!(
                markdown,
                "- Unsupported technologies: {}",
                self.capabilities.unsupported_technologies.join("; ")
            );
        }
        if !self.capabilities.missing_environment.is_empty() {
            let _ = writeln!(
                markdown,
                "- Missing environment: {}",
                self.capabilities.missing_environment.join("; ")
            );
        }
        for step in self.steps {
            let _ = writeln!(
                markdown,
                "\n## {}\n\nStatus {}\n\n{}",
                step.title, step.status, step.summary
            );
            if let Some(tool) = step.tool {
                let _ = writeln!(markdown, "\nMCP tool `{tool}`");
            }
            for path in &step.artifacts {
                let _ = writeln!(markdown, "\n- `{path}`");
            }
        }
        for record in self.records {
            let result = &record["result"];
            match record["tool"].as_str() {
                Some("project_explain_source" | "project_plan_cases") => {
                    let _ = writeln!(markdown, "\n## Source walkthrough");
                    for function in result["functions"].as_array().into_iter().flatten() {
                        let name = function["name"].as_str().unwrap_or("Function");
                        let path = function["path"].as_str().unwrap_or_default();
                        let summary = function["summary"].as_str().unwrap_or_default();
                        let _ = writeln!(
                            markdown,
                            "\n### {name}\n\n`{path}:{}`\n\n{summary}",
                            function["start_line"]
                        );
                        for item in function["behavior"].as_array().into_iter().flatten() {
                            let detail = item["detail"].as_str().unwrap_or_default();
                            let _ = writeln!(markdown, "\n- {detail} (line {})", item["line"]);
                        }
                        for draft in function["test_drafts"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                        {
                            let _ = writeln!(markdown, "\n- Draft case: {draft}");
                        }
                    }
                }
                Some("approved_web_replay" | "project_run_universal_qa") => {
                    let _ = writeln!(markdown, "\n## Recorded browser assertions and actions");
                    for item in result["steps"].as_array().into_iter().flatten() {
                        let id = item["step_id"].as_str().unwrap_or_default();
                        let status = item["status"].as_str().unwrap_or("unknown");
                        let detail = item["detail"].as_str().unwrap_or_default();
                        let _ = writeln!(markdown, "\n- `{id}` — {status}. {detail}");
                        if let Some(assertion) = item.get("assertion").filter(|v| v.is_object()) {
                            let _ = writeln!(markdown, "  - assertion: `{assertion}`");
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(blast) = self
            .graph_summary
            .and_then(|summary| summary.get("blast_radius"))
        {
            let routes = blast["connected_routes"].as_array();
            let files = blast["connected_files"].as_array();
            let ops = blast["connected_operations"].as_array();
            let rules = blast["ba_rules"].as_array();
            if routes.is_some_and(|a| !a.is_empty())
                || files.is_some_and(|a| !a.is_empty())
                || ops.is_some_and(|a| !a.is_empty())
                || rules.is_some_and(|a| !a.is_empty())
            {
                let _ = writeln!(markdown, "\n## Blast radius");
                for route in routes.into_iter().flatten() {
                    let _ = writeln!(
                        markdown,
                        "\n- Connected UI route `{}` ({})",
                        route["name"].as_str().unwrap_or_default(),
                        route["reason"].as_str().unwrap_or_default()
                    );
                }
                for op in ops.into_iter().flatten() {
                    let _ = writeln!(
                        markdown,
                        "\n- Connected operation `{}` in `{}` ({})",
                        op["name"].as_str().unwrap_or_default(),
                        op["path"].as_str().unwrap_or_default(),
                        op["reason"].as_str().unwrap_or_default()
                    );
                }
                for file in files.into_iter().flatten() {
                    let _ = writeln!(
                        markdown,
                        "\n- Connected file `{}` (hop {}, {})",
                        file["path"].as_str().unwrap_or_default(),
                        file["hop"],
                        file["reason"].as_str().unwrap_or_default()
                    );
                }
                for rule in rules.into_iter().flatten().filter_map(Value::as_str) {
                    let _ = writeln!(markdown, "\n- BA rule: {rule}");
                }
            }
        }
        if let Some(logs) = self.backend_logs {
            let _ = writeln!(
                markdown,
                "\n## Backend and runtime logs\n\nEvents: {} · Warnings: {} · HTTP 5xx: {} · Panics: {} · Unexpected errors: {}",
                logs["total_events"],
                logs["warnings"],
                logs["http_5xx"],
                logs["panics"],
                logs["unexpected_errors"]
            );
        }
        if let Some(net) = self.network_lab {
            let _ = writeln!(
                markdown,
                "\n## Network lab monitor\n\nRequests: {} · Failed: {} · HTTP 4xx: {} · HTTP 5xx: {}",
                net["total_requests"], net["failed_requests"], net["http_4xx"], net["http_5xx"]
            );
            if let Some(timings) = net["timings"]
                .as_array()
                .filter(|timings| !timings.is_empty())
            {
                let _ = writeln!(
                    markdown,
                    "\n| Transport | Request | Samples | Minimum (ms) | Median (ms) | Maximum (ms) | p95 (ms) |\n| --- | --- | ---: | ---: | ---: | ---: | ---: |"
                );
                for item in timings {
                    let url = item["url"].as_str().unwrap_or_default().replace('|', "%7C");
                    let method = item["method"].as_str().unwrap_or_default();
                    let ms = |field: &str| {
                        item[field]
                            .as_f64()
                            .map_or_else(|| "—".into(), |value| format!("{value:.1}"))
                    };
                    let _ = writeln!(
                        markdown,
                        "| {} | `{method} {url}` | {} | {} | {} | {} | {} |",
                        item["transport"].as_str().unwrap_or_default(),
                        item["count"],
                        ms("min_ms"),
                        ms("median_ms"),
                        ms("max_ms"),
                        ms("p95_ms")
                    );
                }
            }
        }
        if let Some(cons) = self.console_issues {
            let _ = writeln!(
                markdown,
                "\n## Browser console issues\n\nErrors: {} · Warnings: {} · Exceptions: {}",
                cons["errors"], cons["warnings"], cons["exceptions"]
            );
        }
        if self.cases.is_some() {
            let _ = writeln!(
                markdown,
                "\n## Draft test cases\n\nSee `test-cases.json` for Gemini proposals, source-backed cases, steps, and expected results."
            );
        }
        markdown
    }
}
