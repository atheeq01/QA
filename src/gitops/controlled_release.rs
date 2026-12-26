//! Compare-and-swap promotion for the owned local GitOps target.
use super::{
    func_diff,
    release_gate::{self, ReleaseBindings, ReleaseManifest},
};
use crate::{invoice::sha256, runtime::epoch_ms_now};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};

pub(crate) const DESIRED_REF: &str = "refs/qa-forge/checkout-desired";
const REQUIRED_CHECKS: &[&str] = &["business-rule", "test-plan", "ci", "staging"];
const MAX_AGE_MS: u64 = 5 * 60 * 1000;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct DesiredRelease {
    pub(crate) source_revision: String,
    pub(crate) artifact_sha256: String,
    pub(crate) manifest_sha256: String,
    pub(crate) approved_by: String,
    pub(crate) approved_at_ms: u64,
}

#[derive(Debug, Serialize)]
pub(crate) struct Deployment {
    pub(crate) desired: DesiredRelease,
    pub(crate) observed_sha256: Option<String>,
    pub(crate) verified: bool,
}

pub(crate) fn eligible(
    manifest: &ReleaseManifest,
    expected: &ReleaseBindings,
    evidence: &BTreeMap<&str, Vec<u8>>,
) -> Result<String, String> {
    let digest = release_gate::evaluate(
        manifest,
        expected,
        REQUIRED_CHECKS,
        epoch_ms_now(),
        MAX_AGE_MS,
    )?;
    for check in &manifest.checks {
        let bytes = evidence
            .get(check.id.as_str())
            .ok_or("Required evidence is unavailable.")?;
        if bytes.is_empty() || sha256(bytes) != check.evidence_sha256 {
            return Err("Required evidence is empty or its digest changed.".into());
        }
    }
    Ok(digest)
}

pub(crate) fn promote(
    repo: &Path,
    manifest: &ReleaseManifest,
    expected: &ReleaseBindings,
    evidence: &BTreeMap<&str, Vec<u8>>,
    observe_staging: impl Fn() -> Result<String, String>,
    confirm: impl FnOnce(&str) -> Result<String, String>,
) -> Result<DesiredRelease, String> {
    let apply = || -> Result<String, String> {
        let digest = eligible(manifest, expected, evidence)?;
        let pinned = func_diff::resolve_commit_oid_local(repo, &expected.source_revision)?;
        if pinned.as_str() != expected.source_revision
            || observe_staging()? != expected.artifact_sha256
        {
            return Err(
                "The current checkout staging artifact does not match the approved target.".into(),
            );
        }
        Ok(digest)
    };
    let digest = apply()?;
    let actor = confirm(&digest)?;
    if actor.trim().is_empty() || actor.len() > 256 || actor.chars().any(char::is_control) {
        return Err("The local approver identity is invalid.".into());
    }
    if apply()? != digest {
        return Err("The release changed during approval.".into());
    }

    // A new owned target must be empty. CAS rejects concurrent or replayed writes.
    let unset = "0".repeat(expected.source_revision.len());
    let args = [
        "update-ref",
        DESIRED_REF,
        expected.source_revision.as_str(),
        &unset,
    ]
    .map(str::to_owned);
    let result = func_diff::run_sanitized_git(repo, &args, 4096)?;
    if result.exit_code != Some(0) || result.stdout_exceeded {
        return Err("The protected desired ref already exists or could not be written.".into());
    }
    Ok(DesiredRelease {
        source_revision: expected.source_revision.clone(),
        artifact_sha256: expected.artifact_sha256.clone(),
        manifest_sha256: digest,
        approved_by: actor,
        approved_at_ms: epoch_ms_now(),
    })
}

pub(crate) fn verify_observed(
    repo: &Path,
    desired: DesiredRelease,
    observe: impl FnOnce(&str) -> Result<String, String>,
) -> Deployment {
    let observed_sha256 = func_diff::resolve_commit_oid_local(repo, DESIRED_REF)
        .ok()
        .filter(|current| current.as_str() == desired.source_revision)
        .and_then(|current| {
            observe(current.as_str()).ok().filter(|_| {
                func_diff::resolve_commit_oid_local(repo, DESIRED_REF)
                    .ok()
                    .as_ref()
                    == Some(&current)
            })
        });
    let verified = observed_sha256.as_ref() == Some(&desired.artifact_sha256);
    Deployment {
        desired,
        observed_sha256,
        verified,
    }
}
