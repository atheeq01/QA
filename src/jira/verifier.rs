//! Read-only verification of independent raw observations against an approved rule.
use super::fixture::{self, BuildIdentity, RawEvidence};
use crate::rules::{self, BusinessRule, Layer, Value, Verdict};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CaseFinding {
    pub name: String,
    pub expected_minor: i64,
    pub ui_minor: i64,
    pub api_minor: i64,
    pub sqlite_minor: i64,
    pub verdict: Verdict,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SideReport {
    pub identity: BuildIdentity,
    pub artifact: String,
    pub evidence_sha256: String,
    pub cases: Vec<CaseFinding>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Verification {
    pub verdict: Verdict,
    pub recommendation: String,
    pub detail: String,
    pub baseline: Option<SideReport>,
    pub candidate: Option<SideReport>,
}

impl Verification {
    pub(super) fn unable(detail: impl Into<String>) -> Self {
        Self {
            verdict: Verdict::UnableToVerify,
            recommendation: "Keep the issue open for review.".into(),
            detail: detail.into(),
            baseline: None,
            candidate: None,
        }
    }
}

pub(super) fn verify_side(
    rule: &BusinessRule,
    approved_hash: &str,
    fixture_hash: &str,
    expected: &BuildIdentity,
    raw: &RawEvidence,
    artifact: String,
    evidence_sha256: String,
) -> Result<SideReport, String> {
    rule.validate()?;
    if approved_hash != rule.hash()?
        || raw.identity != *expected
        || raw.fixture_hash != fixture_hash
        || raw.ui.identity != *expected
        || raw.api.identity != *expected
        || raw.sqlite.identity != *expected
        || !raw.cleanup_confirmed
    {
        return Err("Evidence is incomplete or its approved rule, fixture, observed build, or run identity changed.".into());
    }
    fixture::validate_screenshot(&raw.screenshot_png)?;
    let names: BTreeSet<_> = rule
        .worked_examples
        .iter()
        .map(|example| example.name.as_str())
        .collect();
    for values in [&raw.ui.values, &raw.api.values, &raw.sqlite.values] {
        if values.keys().map(String::as_str).collect::<BTreeSet<_>>() != names {
            return Err("A required evidence layer has missing or unexpected cases.".into());
        }
    }
    let mut findings = Vec::new();
    for example in &rule.worked_examples {
        let outputs = rules::evaluate(rule, &example.inputs)?;
        let expected_minor = crate::business_oracle::integer_output(&outputs, "total_minor")?;
        let ui_minor = raw.ui.values[&example.name];
        let api_minor = raw.api.values[&example.name];
        let sqlite_minor = raw.sqlite.values[&example.name];
        let comparison = rules::compare(
            rule,
            &outputs,
            &BTreeMap::from([
                ((Layer::Ui, "total_minor".into()), Value::Integer(ui_minor)),
                (
                    (Layer::Api, "total_minor".into()),
                    Value::Integer(api_minor),
                ),
                (
                    (Layer::Sqlite, "total_minor".into()),
                    Value::Integer(sqlite_minor),
                ),
            ]),
        );
        if comparison.verdict == Verdict::UnableToVerify {
            return Err("A required rule assertion could not be evaluated.".into());
        }
        findings.push(CaseFinding {
            name: example.name.clone(),
            expected_minor,
            ui_minor,
            api_minor,
            sqlite_minor,
            verdict: comparison.verdict,
        });
    }
    Ok(SideReport {
        identity: expected.clone(),
        artifact,
        evidence_sha256,
        cases: findings,
    })
}

pub(super) fn reproduced(baseline: &SideReport, defect_case: &str) -> bool {
    baseline
        .cases
        .iter()
        .any(|item| item.name == defect_case && item.verdict == Verdict::Failed)
}

pub(super) fn compare_pair(
    baseline: SideReport,
    candidate: SideReport,
    defect_case: &str,
) -> Verification {
    let verdict = if !reproduced(&baseline, defect_case)
        || baseline.identity.commit == candidate.identity.commit
        || baseline.identity.run_id == candidate.identity.run_id
        || baseline.identity.target != candidate.identity.target
        || baseline.identity.artifact_sha256 == candidate.identity.artifact_sha256
        || baseline.cases.is_empty()
        || candidate.cases.is_empty()
        || !baseline
            .cases
            .iter()
            .map(|case| (&case.name, case.expected_minor))
            .eq(candidate
                .cases
                .iter()
                .map(|case| (&case.name, case.expected_minor)))
        || candidate
            .cases
            .iter()
            .any(|case| case.verdict == Verdict::UnableToVerify)
    {
        Verdict::UnableToVerify
    } else if candidate
        .cases
        .iter()
        .any(|case| case.verdict == Verdict::Failed)
    {
        Verdict::Failed
    } else {
        Verdict::Verified
    };
    let (recommendation, detail) = match verdict {
        Verdict::Verified => (
            "Recommend closure review.",
            "The pinned baseline reproduced the issue. The distinct candidate met the rule and the registered regression cases.",
        ),
        Verdict::Failed => (
            "Recommend keeping or reopening the issue.",
            "The candidate failed a required business assertion or regression.",
        ),
        Verdict::UnableToVerify => (
            "Keep the issue open for review.",
            "The build pair or required evidence does not support a fix verdict.",
        ),
    };
    Verification {
        verdict,
        recommendation: recommendation.into(),
        detail: detail.into(),
        baseline: Some(baseline),
        candidate: Some(candidate),
    }
}
