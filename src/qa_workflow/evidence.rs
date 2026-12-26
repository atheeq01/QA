use super::{QaStepResult, RuntimeCheck, Step};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{fmt::Write, fs, path::Path};

#[derive(Default)]
pub(super) struct StepEvidence {
    pub(super) code: Option<Value>,
    pub(super) page: Option<Value>,
    pub(super) screenshot: Option<String>,
    pub(super) captures: Vec<(String, String)>,
    pub(super) backend_logs: Option<Value>,
    pub(super) network_lab: Option<Value>,
    pub(super) console_issues: Option<Value>,
}

impl StepEvidence {
    pub(super) fn interpret(
        &mut self,
        step: Step,
        prompt: &str,
        result: &mut QaStepResult,
        output: &mut Value,
    ) {
        result.status = "completed";
        match step {
            Step::Explain => {
                result.summary = output["summary"]
                    .as_str()
                    .unwrap_or("Source inspection completed.")
                    .into();
                if output["functions"].as_array().is_none_or(Vec::is_empty) {
                    result.status = "incomplete";
                }
                self.code = Some(output["functions"].clone());
            }
            Step::AnalyzeAndDraft => {}
            Step::CodeQuality => {
                result.summary = format!(
                    "Inspected {} files and {} functions. Parser gaps: {}.",
                    output["files_scanned"],
                    output["total_functions"],
                    output["parse_error_files"].as_array().map_or(0, Vec::len)
                )
            }
            Step::CompareGit => {
                result.summary = format!(
                    "Compared {} changed files across the requested revisions.",
                    output["changed_paths"].as_array().map_or(0, Vec::len)
                )
            }
            Step::CheckPage => {
                result.summary = "Checked the supplied HTTP expectation and returned HTML. See the individual report cases for verdicts.".into();
                let checks: Vec<_> = output["cases"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|case| {
                        case["id"]
                            .as_str()
                            .is_some_and(|id| id.starts_with("HTTP-") || id.starts_with("UI-"))
                    })
                    .collect();
                result.checks = checks
                    .iter()
                    .filter_map(|case| {
                        let id = case["id"].as_str()?;
                        let kind = if id.starts_with("HTTP-") {
                            "http"
                        } else {
                            "ui"
                        };
                        Some(RuntimeCheck {
                            title: id.into(),
                            status: case["status"].as_str()?.into(),
                            detail: case["detail"].as_str().unwrap_or_default().into(),
                            cleanup: false,
                            kind: Some(kind.into()),
                            target_control: None,
                            expected_route: None,
                            observed_route: None,
                            assertion: None,
                        })
                    })
                    .collect();
                if checks.iter().any(|check| check["status"] == "failed") {
                    result.status = "failed";
                } else if checks.iter().any(|check| check["status"] != "passed") {
                    result.status = "incomplete";
                } else if !checks.is_empty() {
                    result.status = "passed";
                }
                if result.status == "passed"
                    && prompt.to_ascii_lowercase().contains("screenshot")
                    && output["screenshot"].is_null()
                {
                    result.status = "incomplete";
                    result
                        .summary
                        .push_str(" The requested screenshot was unavailable.");
                }
                if let Some(dir) = output["directory"].as_str() {
                    result.artifacts.push(format!("{dir}/QA.md"));
                    if output["screenshot"].is_string() {
                        result.artifacts.push(format!("{dir}/page.png"));
                    }
                }
                self.page = Some(output.clone());
                output.as_object_mut().map(|obj| obj.remove("screenshot"));
            }
            Step::ReplayFixture => {
                result.status = match output["aggregate_status"].as_str() {
                    Some("passed") => "passed",
                    Some("failed") => "failed",
                    _ => "incomplete",
                };
                result.summary = format!(
                    "Approved fixture replay {} completed with {} recorded steps. This is a synthetic fixture result.",
                    output["scenario_id"].as_str().unwrap_or("WEB-FORM-001"),
                    output["steps"].as_array().map_or(0, Vec::len)
                );
                result.checks = output["steps"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| {
                        Some(RuntimeCheck {
                            title: item["step_id"]
                                .as_str()
                                .or_else(|| item["id"].as_str())?
                                .into(),
                            status: item["status"].as_str()?.into(),
                            detail: item["detail"].as_str().unwrap_or_default().into(),
                            cleanup: item["kind"] == "cleanup",
                            kind: item["kind"]
                                .as_str()
                                .map(str::to_owned)
                                .or_else(|| Some("ui".into())),
                            target_control: item["target_control"].as_str().map(str::to_owned),
                            expected_route: item["expected_route"].as_str().map(str::to_owned),
                            observed_route: item["observed_route"].as_str().map(str::to_owned),
                            assertion: item.get("assertion").filter(|v| !v.is_null()).cloned(),
                        })
                    })
                    .collect();
                result.artifacts = output["steps"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|item| item["artifacts"].as_array().into_iter().flatten())
                    .filter_map(Value::as_str)
                    .take(12)
                    .map(str::to_owned)
                    .collect();
                self.screenshot = result
                    .artifacts
                    .iter()
                    .find_map(|path| screenshot_data(path));
                if result.status == "passed" && self.screenshot.is_none() {
                    result.status = "incomplete";
                    result
                        .summary
                        .push_str(" The screenshot could not be loaded.");
                }
            }
            Step::VerifySelectedRuntime => {
                result.status = match output["aggregate_status"].as_str() {
                    Some("passed") => "passed",
                    Some("failed") => "failed",
                    Some("error") => "error",
                    Some("cancelled") => "cancelled",
                    Some("blocked") => "blocked",
                    _ => "inconclusive",
                };
                let runtime_steps = output["steps"].as_array().into_iter().flatten();
                result.checks = runtime_steps
                    .filter_map(|item| {
                        Some(RuntimeCheck {
                            title: item["step_id"].as_str()?.into(),
                            status: item["status"].as_str()?.into(),
                            detail: item["detail"].as_str().unwrap_or_default().into(),
                            cleanup: item["kind"] == "cleanup",
                            kind: item["kind"].as_str().map(str::to_owned),
                            target_control: item["target_control"].as_str().map(str::to_owned),
                            expected_route: item["expected_route"].as_str().map(str::to_owned),
                            observed_route: item["observed_route"].as_str().map(str::to_owned),
                            assertion: item.get("assertion").filter(|v| !v.is_null()).cloned(),
                        })
                    })
                    .collect();
                result.summary = result
                    .checks
                    .iter()
                    .map(|item| format!("{} — {}. {}", item.title, item.status, item.detail))
                    .collect::<Vec<_>>()
                    .join("\n");
                if let Some(app) = output["application_binary"].as_str() {
                    let _ = write!(result.summary, "\nTested application binary {app}");
                }
                result.artifacts = output["artifacts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                self.captures = result
                    .artifacts
                    .iter()
                    .filter_map(|path| {
                        let image = screenshot_data(path)?;
                        let label = Path::new(path).file_stem()?.to_str()?.replace('-', " ");
                        Some((label, image))
                    })
                    .collect();
                if !output["backend_logs"].is_null() {
                    self.backend_logs = Some(output["backend_logs"].clone());
                }
                if !output["network_lab"].is_null() {
                    self.network_lab = Some(output["network_lab"].clone());
                }
                if !output["console_issues"].is_null() {
                    self.console_issues = Some(output["console_issues"].clone());
                }
            }
        }
    }
}

pub(super) fn screenshot_data(raw: &str) -> Option<String> {
    let root = crate::runtime::resolve_qa_data_subdir("visual").ok()?;
    let path = Path::new(raw).canonicalize().ok()?;
    if !path.starts_with(root)
        || path.extension()?.to_str()? != "png"
        || fs::metadata(&path).ok()?.len() > 1_500_000
    {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    bytes
        .starts_with(b"\x89PNG\r\n\x1a\n")
        .then(|| format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requested_page_capture_is_required_and_kept_out_of_the_evidence_record() {
        for (image, expected_status) in [(None, "incomplete"), (Some("fixture-png"), "passed")] {
            let mut evidence = StepEvidence::default();
            let mut outcome = QaStepResult {
                title: "Check page",
                tool: Some("project_review_page"),
                status: "blocked",
                summary: String::new(),
                artifacts: Vec::new(),
                checks: Vec::new(),
            };
            let mut output = json!({
                "cases": [{"id": "HTTP-01", "status": "passed"}],
                "screenshot": image,
            });

            evidence.interpret(
                Step::CheckPage,
                "Take a screenshot",
                &mut outcome,
                &mut output,
            );

            assert_eq!(outcome.status, expected_status);
            assert_eq!(evidence.page.unwrap()["screenshot"].as_str(), image);
            assert!(output.get("screenshot").is_none());
        }
    }
}
