//! Traceable test-case review, redacted offline evidence export, and defect retest linking.
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const EVIDENCE_BUNDLE_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewedTestCase {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub requirement_id: String,
    #[serde(default)]
    pub requirement_version: String,
    pub expected: String,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub approved: bool,
    #[serde(default)]
    pub reviewed_by: Option<String>,
    #[serde(default)]
    pub last_run_id: Option<String>,
    #[serde(default)]
    pub assertion_ids: Vec<String>,
    #[serde(default = "default_unverified")]
    pub status: String,
}

fn default_unverified() -> String {
    "unverified".into()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleCheckRecord {
    pub id: String,
    pub title: String,
    pub status: String,
    pub expected: String,
    pub actual: String,
    #[serde(default)]
    pub kind: Option<String>,
}

impl BundleCheckRecord {
    pub(super) fn is_transport_error(&self) -> bool {
        self.status == "error" && self.kind.as_deref() == Some("http_transport")
    }

    pub(super) fn is_failure(&self) -> bool {
        matches!(self.status.as_str(), "failed" | "error") && !self.is_transport_error()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleStepRecord {
    pub title: String,
    #[serde(default)]
    pub tool: Option<String>,
    pub status: String,
    pub summary: String,
    #[serde(default)]
    pub artifacts: Vec<String>,
    #[serde(default)]
    pub checks: Vec<BundleCheckRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefectRecord {
    pub defect_id: String,
    pub original_run_id: String,
    pub assertion_id: String,
    pub title: String,
    pub expected: String,
    pub actual: String,
    pub status: String,
    pub created_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetestLink {
    pub defect_id: String,
    pub original_run_id: String,
    pub original_status: String,
    pub retest_run_id: String,
    pub retest_status: String,
    pub linked_at_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OfflineEvidenceBundle {
    pub schema_version: u32,
    pub build_version: String,
    pub source_revision: Option<String>,
    pub run_id: String,
    pub workspace_id: String,
    pub goal: String,
    pub requirement_version: Option<String>,
    pub cases: Vec<ReviewedTestCase>,
    pub steps: Vec<BundleStepRecord>,
    pub defects: Vec<DefectRecord>,
    #[serde(default)]
    pub retest_history: Vec<RetestLink>,
    pub redacted: bool,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Approves a reviewed test case without marking it passed; execution evidence is still required.
pub fn approve_draft_case(case: &mut ReviewedTestCase, reviewer: &str) -> Result<(), String> {
    let reviewer = reviewer.trim();
    if reviewer.is_empty() {
        return Err("Reviewer identity is required to approve a test case.".into());
    }
    if case.title.trim().is_empty() || case.expected.trim().is_empty() {
        return Err(
            "Test case title and expected outcome must be non-empty before approval.".into(),
        );
    }
    case.approved = true;
    case.reviewed_by = Some(reviewer.to_owned());
    // Approval never implies execution pass.
    if case.last_run_id.is_none() || case.status == "passed" {
        case.status = "unverified".into();
    }
    Ok(())
}

/// Links executed assertion outcomes to an approved test case and derives its verdict from evidence.
pub fn link_run_to_case(
    case: &mut ReviewedTestCase,
    run_id: &str,
    assertion_results: &[(&str, &str)],
) {
    case.last_run_id = Some(run_id.to_owned());
    case.assertion_ids = assertion_results
        .iter()
        .map(|(id, _)| (*id).to_owned())
        .collect();
    if !case.approved || assertion_results.is_empty() {
        case.status = "unverified".into();
        return;
    }
    if assertion_results
        .iter()
        .any(|(_, status)| matches!(*status, "failed" | "error" | "blocked"))
    {
        case.status = "failed".into();
    } else if assertion_results
        .iter()
        .all(|(_, status)| *status == "passed")
    {
        case.status = "passed".into();
    } else {
        case.status = "unverified".into();
    }
}

/// Scrubs synthetic/API secret patterns and bearer tokens before offline bundle export.
pub fn redact_bundle_text(raw: &str) -> String {
    let (scrubbed, _) = crate::observability::redact_log_line(raw);
    let tokens: Vec<&str> = scrubbed.split_whitespace().collect();
    let mut out = Vec::with_capacity(tokens.len());
    let mut hide_next = false;
    for tok in tokens {
        if hide_next {
            out.push("[REDACTED]");
            hide_next = false;
            continue;
        }
        if tok.eq_ignore_ascii_case("bearer") {
            out.push("Bearer");
            hide_next = true;
            continue;
        }
        let clean = tok.trim_matches(|c: char| matches!(c, ',' | ';' | '"' | '\'' | ')' | '('));
        if (clean.starts_with("sk-")
            || clean.starts_with("ghp_")
            || clean.starts_with("github_pat_")
            || clean.starts_with("AKIA")
            || clean.starts_with("AIza")
            || clean.starts_with("xoxb-"))
            && clean.len() > 8
        {
            out.push("[REDACTED]");
        } else {
            out.push(tok);
        }
    }
    if out.is_empty() {
        return scrubbed;
    }
    out.join(" ")
}

/// Builds and atomically writes a redacted offline evidence bundle with build and run identity.
#[allow(clippy::too_many_arguments)]
pub fn export_redacted_bundle(
    directory: &Path,
    workspace_id: &str,
    run_id: &str,
    source_revision: Option<&str>,
    goal: &str,
    requirement_version: Option<&str>,
    cases: &[ReviewedTestCase],
    steps: &[BundleStepRecord],
) -> Result<PathBuf, String> {
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let ts = now_ms();
    let mut defects = Vec::new();
    let redacted_steps: Vec<BundleStepRecord> = steps
        .iter()
        .map(|step| {
            let mut copy = step.clone();
            copy.title = redact_bundle_text(&step.title);
            copy.summary = redact_bundle_text(&step.summary);
            copy.artifacts = step
                .artifacts
                .iter()
                .map(|a| redact_bundle_text(a))
                .collect();
            copy.checks = step
                .checks
                .iter()
                .map(|c| {
                    let mut cc = c.clone();
                    cc.expected = redact_bundle_text(&c.expected);
                    cc.actual = redact_bundle_text(&c.actual);
                    if cc.is_failure() || cc.status == "blocked" {
                        defects.push(DefectRecord {
                            defect_id: format!("DEF-{run_id}-{}", defects.len() + 1),
                            original_run_id: run_id.to_owned(),
                            assertion_id: cc.id.clone(),
                            title: cc.title.clone(),
                            expected: cc.expected.clone(),
                            actual: cc.actual.clone(),
                            status: cc.status.clone(),
                            created_at_ms: ts,
                        });
                    }
                    cc
                })
                .collect();
            if defects.is_empty() && step_has_failure(&copy) {
                defects.push(DefectRecord {
                    defect_id: format!("DEF-{run_id}-1"),
                    original_run_id: run_id.to_owned(),
                    assertion_id: copy.title.clone(),
                    title: copy.title.clone(),
                    expected: "Workflow step passes".into(),
                    actual: copy.summary.clone(),
                    status: copy.status.clone(),
                    created_at_ms: ts,
                });
            }
            copy
        })
        .collect();

    let redacted_cases: Vec<ReviewedTestCase> = cases
        .iter()
        .map(|case| {
            let mut c = case.clone();
            c.title = redact_bundle_text(&case.title);
            c.expected = redact_bundle_text(&case.expected);
            c.steps = case.steps.iter().map(|s| redact_bundle_text(s)).collect();
            c
        })
        .collect();

    let bundle = OfflineEvidenceBundle {
        schema_version: EVIDENCE_BUNDLE_SCHEMA_VERSION,
        build_version: env!("CARGO_PKG_VERSION").to_owned(),
        source_revision: source_revision.map(str::to_owned),
        run_id: run_id.to_owned(),
        workspace_id: workspace_id.to_owned(),
        goal: redact_bundle_text(goal),
        requirement_version: requirement_version.map(str::to_owned),
        cases: redacted_cases,
        steps: redacted_steps,
        defects,
        retest_history: Vec::new(),
        redacted: true,
    };

    let target = directory.join("evidence-bundle.json");
    let bytes = serde_json::to_vec_pretty(&bundle).map_err(|e| e.to_string())?;
    crate::cli::write_atomic(&target, &bytes)?;
    Ok(target)
}

/// Loads a previously exported evidence bundle offline without network or provider access.
pub fn load_offline_bundle(path: &Path) -> Result<OfflineEvidenceBundle, String> {
    const MAX_BUNDLE_BYTES: u64 = 16 * 1024 * 1024;
    let file = fs::File::open(path).map_err(|e| format!("Reading offline evidence bundle: {e}"))?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(file, MAX_BUNDLE_BYTES + 1),
        &mut bytes,
    )
    .map_err(|e| format!("Reading offline evidence bundle: {e}"))?;
    if bytes.len() as u64 > MAX_BUNDLE_BYTES {
        return Err("Offline evidence bundle exceeds 16 MiB limit.".to_string());
    }
    let bundle: OfflineEvidenceBundle = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Parsing offline evidence bundle: {e}"))?;
    if bundle.schema_version != EVIDENCE_BUNDLE_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported evidence bundle schema version {}.",
            bundle.schema_version
        ));
    }
    Ok(bundle)
}

/// Links a new retest run to an existing defect while preserving the original defect and run result.
pub fn retest_against_defect(
    bundle: &mut OfflineEvidenceBundle,
    defect_id: &str,
    retest_run_id: &str,
    retest_steps: &[BundleStepRecord],
) -> Result<RetestLink, String> {
    let defect = bundle
        .defects
        .iter()
        .find(|d| d.defect_id == defect_id)
        .ok_or_else(|| format!("Defect '{defect_id}' not found in evidence bundle."))?;
    let retest_run_id = retest_run_id.trim();
    if retest_run_id.is_empty() || retest_run_id == defect.original_run_id.trim() {
        return Err("Retest must have a distinct non-empty run_id.".into());
    }
    let same_assertion = |check: &&BundleCheckRecord| check.id == defect.assertion_id;
    let mut original = bundle
        .steps
        .iter()
        .flat_map(|s| &s.checks)
        .filter(same_assertion);
    let mut repeated = retest_steps
        .iter()
        .flat_map(|s| &s.checks)
        .filter(same_assertion);
    // A step-level defect or an ambiguous assertion ID cannot prove a fix.
    let verified = match (original.next(), repeated.next()) {
        (Some(before), Some(after)) => {
            !before.id.trim().is_empty()
                && original.next().is_none()
                && repeated.next().is_none()
                && matches!(before.status.as_str(), "failed" | "error" | "blocked")
                && before.kind == after.kind
                && !before.expected.trim().is_empty()
                && before.expected == defect.expected
                && before.expected == after.expected
                && !after.actual.trim().is_empty()
                && after.status == "passed"
        }
        _ => false,
    };
    let retest_status = if retest_steps.iter().any(step_has_failure) {
        "failed".to_owned()
    } else if verified
        && retest_steps
            .iter()
            .all(|s| s.status == "passed" && s.checks.iter().all(|c| c.status == "passed"))
    {
        "passed".to_owned()
    } else {
        "unverified".to_owned()
    };
    let link = RetestLink {
        defect_id: defect.defect_id.clone(),
        original_run_id: defect.original_run_id.clone(),
        original_status: defect.status.clone(),
        retest_run_id: retest_run_id.to_owned(),
        retest_status,
        linked_at_ms: now_ms(),
    };
    bundle.retest_history.push(link.clone());
    Ok(link)
}

fn step_has_failure(step: &BundleStepRecord) -> bool {
    matches!(step.status.as_str(), "failed" | "blocked")
        || step
            .checks
            .iter()
            .any(|c| c.is_failure() || c.status == "blocked")
        || step.status == "error"
            && !step
                .checks
                .iter()
                .any(BundleCheckRecord::is_transport_error)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExecutionVerdict {
    Passed,
    Failed,
    Blocked,
    #[serde(rename = "Unable to verify")]
    UnableToVerify,
    #[serde(rename = "Not executed")]
    NotExecuted,
    #[serde(rename = "Partial execution")]
    PartialExecution,
}

impl ExecutionVerdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => "Passed",
            Self::Failed => "Failed",
            Self::Blocked => "Blocked",
            Self::UnableToVerify => "Unable to verify",
            Self::NotExecuted => "Not executed",
            Self::PartialExecution => "Partial execution",
        }
    }
}

/// Evaluate one of the six mandatory execution verdicts strictly from runtime evidence.
/// Never returns `Passed` from code analysis, a generated test case, or a UI-only message
/// without an independent backend/DB/contract oracle.
pub fn evaluate_independent_verdict(
    executed: bool,
    blocked_reason: Option<&str>,
    checks: &[BundleCheckRecord],
    has_independent_oracle: bool,
    code_or_draft_only: bool,
) -> ExecutionVerdict {
    if blocked_reason.is_some_and(|r| !r.trim().is_empty()) {
        return ExecutionVerdict::Blocked;
    }
    if !executed {
        return ExecutionVerdict::NotExecuted;
    }
    if code_or_draft_only {
        return ExecutionVerdict::UnableToVerify;
    }
    if checks.iter().any(BundleCheckRecord::is_failure) {
        return ExecutionVerdict::Failed;
    }
    if checks.is_empty()
        || !has_independent_oracle
        || checks.iter().any(BundleCheckRecord::is_transport_error)
    {
        return ExecutionVerdict::UnableToVerify;
    }
    if checks
        .iter()
        .any(|c| matches!(c.status.as_str(), "skipped" | "not_executed" | "unverified"))
    {
        return ExecutionVerdict::PartialExecution;
    }
    if checks.iter().any(|c| c.status == "passed")
        && checks
            .iter()
            .all(|c| matches!(c.status.as_str(), "passed" | "warning"))
    {
        ExecutionVerdict::Passed
    } else {
        ExecutionVerdict::UnableToVerify
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chk(id: &str, status: &str) -> BundleCheckRecord {
        BundleCheckRecord {
            id: id.into(),
            title: id.into(),
            status: status.into(),
            expected: "ok".into(),
            actual: "ok".into(),
            kind: None,
        }
    }

    #[test]
    fn enforces_all_six_mandatory_verdicts_and_blocks_false_passes() {
        assert_eq!(
            evaluate_independent_verdict(true, Some("Missing DB"), &[], false, false),
            ExecutionVerdict::Blocked
        );
        assert_eq!(
            evaluate_independent_verdict(false, None, &[], false, false),
            ExecutionVerdict::NotExecuted
        );
        assert_eq!(
            evaluate_independent_verdict(true, None, &[chk("ui", "passed")], true, true),
            ExecutionVerdict::UnableToVerify
        );
        assert_eq!(
            evaluate_independent_verdict(true, None, &[chk("ui_msg", "passed")], false, false),
            ExecutionVerdict::UnableToVerify
        );
        assert_eq!(
            evaluate_independent_verdict(
                true,
                None,
                &[chk("ui", "passed"), chk("db", "failed")],
                true,
                false
            ),
            ExecutionVerdict::Failed
        );
        assert_eq!(
            evaluate_independent_verdict(
                true,
                None,
                &[chk("ui", "passed"), chk("db", "skipped")],
                true,
                false
            ),
            ExecutionVerdict::PartialExecution
        );
        assert_eq!(
            evaluate_independent_verdict(
                true,
                None,
                &[
                    chk("ui", "passed"),
                    chk("api", "passed"),
                    chk("db", "passed")
                ],
                true,
                false
            ),
            ExecutionVerdict::Passed
        );
    }
}
