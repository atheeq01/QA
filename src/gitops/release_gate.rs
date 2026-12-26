//! Business application release control gate.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::invoice::sha256;

const SCHEMA_VERSION: &str = "1.0";
const MAX_CHECKS: usize = 128;
const MAX_TOKEN_LEN: usize = 128;

/// Canonical bindings identifying the exact business application release scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseBindings {
    pub source_revision: String,
    pub artifact_sha256: String,
    pub ba_version: String,
    pub rule_hash: String,
    pub plan_sha256: String,
    pub fixture_sha256: String,
    pub environment: String,
    pub graph_revision: String,
}

impl ReleaseBindings {
    /// Computes the deterministic canonical SHA-256 hex digest of these bindings.
    pub fn canonical_digest(&self) -> String {
        let mut buf = Vec::with_capacity(512);
        buf.extend_from_slice(b"release_bindings_v1\0");
        for (name, val) in [
            ("source_revision", &self.source_revision),
            ("artifact_sha256", &self.artifact_sha256),
            ("ba_version", &self.ba_version),
            ("rule_hash", &self.rule_hash),
            ("plan_sha256", &self.plan_sha256),
            ("fixture_sha256", &self.fixture_sha256),
            ("environment", &self.environment),
            ("graph_revision", &self.graph_revision),
        ] {
            push_lp(&mut buf, name.as_bytes());
            push_lp(&mut buf, val.as_bytes());
        }
        sha256(&buf)
    }

    fn validate(&self) -> Result<(), String> {
        if !is_lower_hex(&self.source_revision, &[40, 64]) {
            return Err("source_revision must be 40 or 64 lowercase hex chars".into());
        }
        for (name, val) in [
            ("artifact_sha256", &self.artifact_sha256),
            ("rule_hash", &self.rule_hash),
            ("plan_sha256", &self.plan_sha256),
            ("fixture_sha256", &self.fixture_sha256),
            ("graph_revision", &self.graph_revision),
        ] {
            if !is_lower_sha256(val) {
                return Err(format!("{name} must be 64 lowercase hex chars"));
            }
        }
        validate_token("ba_version", &self.ba_version)?;
        validate_token("environment", &self.environment)
    }
}

/// Outcome disposition of an individual release verification check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CheckDisposition {
    Passed,
    Failed,
    Blocked,
    Error,
    Skipped,
    Unknown,
}

impl CheckDisposition {
    fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "Passed",
            Self::Failed => "Failed",
            Self::Blocked => "Blocked",
            Self::Error => "Error",
            Self::Skipped => "Skipped",
            Self::Unknown => "Unknown",
        }
    }
}

/// Trusted check report entry bound to a release manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub disposition: CheckDisposition,
    pub evidence_sha256: String,
    pub manifest_bindings_sha256: String,
    pub observed_at_ms: u64,
}

/// Release manifest submitted to the business application release gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseManifest {
    pub schema_version: String,
    pub bindings: ReleaseBindings,
    pub checks: Vec<Check>,
}

/// Evaluates `manifest` against trusted `expected_bindings`, `required_check_ids`,
/// and freshness window `(now_ms, max_age_ms)`, returning the canonical manifest
/// digest on success.
pub fn evaluate(
    manifest: &ReleaseManifest,
    expected_bindings: &ReleaseBindings,
    required_check_ids: &[&str],
    now_ms: u64,
    max_age_ms: u64,
) -> Result<String, String> {
    if manifest.schema_version != SCHEMA_VERSION {
        return Err(format!("schema_version must be '{SCHEMA_VERSION}'"));
    }
    if now_ms == 0 || max_age_ms == 0 {
        return Err("now_ms and max_age_ms must be greater than zero".into());
    }
    if required_check_ids.is_empty() || required_check_ids.len() > MAX_CHECKS {
        return Err(format!("required_check_ids count must be 1..={MAX_CHECKS}"));
    }
    if manifest.checks.len() > MAX_CHECKS {
        return Err(format!("manifest.checks exceeds max {MAX_CHECKS}"));
    }

    expected_bindings.validate()?;
    if manifest.bindings != *expected_bindings {
        return Err("manifest bindings do not match expected_bindings".into());
    }
    let bindings_digest = expected_bindings.canonical_digest();

    let mut required = HashSet::with_capacity(required_check_ids.len());
    for &id in required_check_ids {
        validate_token("required_check_id", id)?;
        if !required.insert(id) {
            return Err(format!("duplicate required check id '{id}'"));
        }
    }

    let mut seen = HashSet::with_capacity(manifest.checks.len());
    for check in &manifest.checks {
        validate_token("check.id", &check.id)?;
        if !seen.insert(check.id.as_str()) {
            return Err(format!("duplicate check '{}'", check.id));
        }
        if !required.contains(check.id.as_str()) {
            return Err(format!("unexpected check '{}'", check.id));
        }
        if check.manifest_bindings_sha256 != bindings_digest {
            return Err(format!("check '{}' bindings digest mismatch", check.id));
        }
        if !is_lower_sha256(&check.evidence_sha256) {
            return Err(format!("check '{}' invalid evidence_sha256", check.id));
        }
        if check.observed_at_ms == 0 || check.observed_at_ms > now_ms {
            return Err(format!(
                "check '{}' invalid or future observed_at_ms",
                check.id
            ));
        }
        if now_ms - check.observed_at_ms > max_age_ms {
            return Err(format!("check '{}' is stale", check.id));
        }
        if check.disposition != CheckDisposition::Passed {
            return Err(format!("check '{}' did not pass", check.id));
        }
    }

    if seen.len() != required.len() {
        return Err("missing one or more required checks".into());
    }

    Ok(canonical_manifest_digest(manifest, &bindings_digest))
}

fn canonical_manifest_digest(manifest: &ReleaseManifest, bindings_digest: &str) -> String {
    let mut sorted: Vec<&Check> = manifest.checks.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));

    let mut buf = Vec::with_capacity(1024);
    buf.extend_from_slice(b"release_manifest_v1\0");
    push_lp(&mut buf, manifest.schema_version.as_bytes());
    push_lp(&mut buf, bindings_digest.as_bytes());
    buf.extend_from_slice(&(sorted.len() as u64).to_le_bytes());
    for c in sorted {
        push_lp(&mut buf, c.id.as_bytes());
        push_lp(&mut buf, c.disposition.as_str().as_bytes());
        push_lp(&mut buf, c.evidence_sha256.as_bytes());
        push_lp(&mut buf, c.manifest_bindings_sha256.as_bytes());
        buf.extend_from_slice(&c.observed_at_ms.to_le_bytes());
    }
    sha256(&buf)
}

fn push_lp(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    buf.extend_from_slice(bytes);
}

fn is_lower_sha256(s: &str) -> bool {
    is_lower_hex(s, &[64])
}

fn is_lower_hex(s: &str, lens: &[usize]) -> bool {
    lens.contains(&s.len()) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_token(field: &str, s: &str) -> Result<(), String> {
    if s.is_empty() || s.len() > MAX_TOKEN_LEN {
        return Err(format!("{field} length must be 1..={MAX_TOKEN_LEN}"));
    }
    if !s
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.'))
    {
        return Err(format!("{field} must be stable ASCII token characters"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIT_REV_40: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
    const GIT_REV_64: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const ARTIFACT_SHA256: &str =
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    const RULE_HASH: &str = "486ea46224d1bb4fb680f34f7c9ad96a8f24ec88be73ea8e5a6c65260e9cb8a7";
    const PLAN_SHA256: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    const FIXTURE_SHA256: &str = "60303ae22b998861bce3b28f33eec1be758a213c86c93c076dbe9f558c11c752";
    const GRAPH_REVISION: &str = "d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2d2";
    const EVIDENCE_A: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    const EVIDENCE_B: &str = "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9";

    const NOW_MS: u64 = 1_764_670_000_000;
    const MAX_AGE_MS: u64 = 300_000;

    fn sample_bindings() -> ReleaseBindings {
        ReleaseBindings {
            source_revision: GIT_REV_40.into(),
            artifact_sha256: ARTIFACT_SHA256.into(),
            ba_version: "2.14.0".into(),
            rule_hash: RULE_HASH.into(),
            plan_sha256: PLAN_SHA256.into(),
            fixture_sha256: FIXTURE_SHA256.into(),
            environment: "production".into(),
            graph_revision: GRAPH_REVISION.into(),
        }
    }

    fn passing_check(id: &str, bindings_digest: &str, observed_at_ms: u64) -> Check {
        Check {
            id: id.into(),
            disposition: CheckDisposition::Passed,
            evidence_sha256: if id == "policy_eval" {
                EVIDENCE_A.into()
            } else {
                EVIDENCE_B.into()
            },
            manifest_bindings_sha256: bindings_digest.into(),
            observed_at_ms,
        }
    }

    fn valid_manifest(bindings: &ReleaseBindings) -> ReleaseManifest {
        let d = bindings.canonical_digest();
        ReleaseManifest {
            schema_version: "1.0".into(),
            bindings: bindings.clone(),
            checks: vec![
                passing_check("policy_eval", &d, NOW_MS - 10_000),
                passing_check("fixture_replay", &d, NOW_MS - 5_000),
            ],
        }
    }

    #[test]
    fn evaluate_returns_canonical_manifest_digest_independent_of_check_order() {
        let expected = sample_bindings();
        let m1 = valid_manifest(&expected);
        let mut m2 = m1.clone();
        m2.checks.reverse();

        let d1 = evaluate(
            &m1,
            &expected,
            &["policy_eval", "fixture_replay"],
            NOW_MS,
            MAX_AGE_MS,
        )
        .unwrap();
        let d2 = evaluate(
            &m2,
            &expected,
            &["fixture_replay", "policy_eval"],
            NOW_MS,
            MAX_AGE_MS,
        )
        .unwrap();

        assert_eq!(d1, d2);
        assert_ne!(d1, expected.canonical_digest());

        let mut m3 = m1.clone();
        m3.checks[0].observed_at_ms -= 1;
        let d3 = evaluate(
            &m3,
            &expected,
            &["policy_eval", "fixture_replay"],
            NOW_MS,
            MAX_AGE_MS,
        )
        .unwrap();
        assert_ne!(d1, d3);
    }

    #[test]
    fn evaluate_accepts_sha256_git_rev_and_exact_max_age_boundary() {
        let mut expected = sample_bindings();
        expected.source_revision = GIT_REV_64.into();
        let d = expected.canonical_digest();
        let manifest = ReleaseManifest {
            schema_version: "1.0".into(),
            bindings: expected.clone(),
            checks: vec![
                passing_check("policy_eval", &d, NOW_MS - MAX_AGE_MS),
                passing_check("fixture_replay", &d, NOW_MS),
            ],
        };

        assert!(
            evaluate(
                &manifest,
                &expected,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_ok()
        );
    }

    #[test]
    fn evaluate_rejects_schema_version_and_age_window_zero() {
        let expected = sample_bindings();
        let mut bad_ver = valid_manifest(&expected);
        bad_ver.schema_version = "1.1".into();
        assert!(
            evaluate(
                &bad_ver,
                &expected,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );

        let valid = valid_manifest(&expected);
        assert!(
            evaluate(
                &valid,
                &expected,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                0
            )
            .is_err()
        );
        assert!(
            evaluate(
                &valid,
                &expected,
                &["policy_eval", "fixture_replay"],
                0,
                MAX_AGE_MS
            )
            .is_err()
        );
    }

    #[test]
    fn evaluate_rejects_invalid_hashes_and_tokens() {
        let mut bad_git = sample_bindings();
        bad_git.source_revision = "abc123".into();
        assert!(
            evaluate(
                &valid_manifest(&bad_git),
                &bad_git,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );

        let mut bad_graph = sample_bindings();
        bad_graph.graph_revision = "graph-rev-42".into();
        assert!(
            evaluate(
                &valid_manifest(&bad_graph),
                &bad_graph,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );

        let mut bad_rule = sample_bindings();
        bad_rule.rule_hash = RULE_HASH.to_uppercase();
        assert!(
            evaluate(
                &valid_manifest(&bad_rule),
                &bad_rule,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );

        let mut bad_env = sample_bindings();
        bad_env.environment = "prod env".into();
        assert!(
            evaluate(
                &valid_manifest(&bad_env),
                &bad_env,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );
    }

    #[test]
    fn evaluate_rejects_over_128_checks() {
        let expected = sample_bindings();
        let d = expected.canonical_digest();
        let mut checks = Vec::with_capacity(MAX_CHECKS + 1);
        let mut ids = Vec::with_capacity(MAX_CHECKS + 1);
        for i in 0..=MAX_CHECKS {
            ids.push(format!("check_{i}"));
        }
        for id in &ids {
            checks.push(passing_check(id, &d, NOW_MS));
        }
        let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let manifest = ReleaseManifest {
            schema_version: "1.0".into(),
            bindings: expected.clone(),
            checks,
        };
        assert!(evaluate(&manifest, &expected, &id_refs, NOW_MS, MAX_AGE_MS).is_err());
    }

    #[test]
    fn evaluate_rejects_scope_replay_missing_extra_duplicate_and_non_passed() {
        let expected = sample_bindings();
        let mut other = expected.clone();
        other.environment = "staging".into();
        assert!(
            evaluate(
                &valid_manifest(&other),
                &expected,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );

        let mut replayed = valid_manifest(&expected);
        replayed.checks[0].manifest_bindings_sha256 = other.canonical_digest();
        assert!(
            evaluate(
                &replayed,
                &expected,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );

        let mut missing = valid_manifest(&expected);
        missing.checks.pop();
        assert!(
            evaluate(
                &missing,
                &expected,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );

        let mut extra = valid_manifest(&expected);
        extra
            .checks
            .push(passing_check("extra", &expected.canonical_digest(), NOW_MS));
        assert!(
            evaluate(
                &extra,
                &expected,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );

        let mut dup = valid_manifest(&expected);
        dup.checks.push(passing_check(
            "policy_eval",
            &expected.canonical_digest(),
            NOW_MS,
        ));
        assert!(
            evaluate(
                &dup,
                &expected,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );

        for disp in [
            CheckDisposition::Failed,
            CheckDisposition::Blocked,
            CheckDisposition::Error,
            CheckDisposition::Skipped,
            CheckDisposition::Unknown,
        ] {
            let mut m = valid_manifest(&expected);
            m.checks[0].disposition = disp;
            assert!(
                evaluate(
                    &m,
                    &expected,
                    &["policy_eval", "fixture_replay"],
                    NOW_MS,
                    MAX_AGE_MS
                )
                .is_err()
            );
        }
    }

    #[test]
    fn evaluate_rejects_stale_future_and_zero_observed_timestamps() {
        let expected = sample_bindings();

        let mut stale = valid_manifest(&expected);
        stale.checks[0].observed_at_ms = NOW_MS - MAX_AGE_MS - 1;
        assert!(
            evaluate(
                &stale,
                &expected,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );

        let mut future = valid_manifest(&expected);
        future.checks[0].observed_at_ms = NOW_MS + 1;
        assert!(
            evaluate(
                &future,
                &expected,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );

        let mut zero = valid_manifest(&expected);
        zero.checks[0].observed_at_ms = 0;
        assert!(
            evaluate(
                &zero,
                &expected,
                &["policy_eval", "fixture_replay"],
                NOW_MS,
                MAX_AGE_MS
            )
            .is_err()
        );
    }
}
