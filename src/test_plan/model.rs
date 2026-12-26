use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::invoice::sha256;

/// Supported schema versions for typed test plans.
pub const ALLOWED_SCHEMA_VERSIONS: &[&str] = &["1.0"];
/// Maximum JSON payload size accepted by `TestCase::from_json` (64 KiB).
pub const MAX_JSON_BYTES: usize = 64 * 1024;
/// Maximum number of steps allowed in a single test case.
pub const MAX_STEPS: usize = 64;
/// Maximum byte length for symbolic identifiers and targets.
pub const MAX_TOKEN_LEN: usize = 128;

const ALLOWED_HTTP_METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

/// Immutable provenance and fixture bindings for a test plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bindings {
    pub source_revision: String,
    pub graph_revision: String,
    pub story_id: String,
    pub rule_id: String,
    pub ba_version: String,
    pub approved_rule_hash: String,
    pub fixture_hash: String,
    pub environment: String,
}

impl Bindings {
    /// Validates structural and formatting constraints on all binding fields.
    ///
    /// Freshness and external evidence resolution are integration responsibilities.
    pub fn validate(&self) -> Result<(), String> {
        validate_hex_len("bindings.source_revision", &self.source_revision, &[40, 64])?;
        validate_hex_len("bindings.graph_revision", &self.graph_revision, &[64])?;
        validate_story_id("bindings.story_id", &self.story_id)?;
        validate_token("bindings.rule_id", &self.rule_id)?;
        validate_token("bindings.ba_version", &self.ba_version)?;
        validate_hex_len(
            "bindings.approved_rule_hash",
            &self.approved_rule_hash,
            &[64],
        )?;
        validate_hex_len("bindings.fixture_hash", &self.fixture_hash, &[64])?;
        validate_token("bindings.environment", &self.environment)?;
        Ok(())
    }
}

/// Allowlisted operations for typed test steps, tagged by `"op"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
pub enum Action {
    #[serde(rename = "ui.inspect")]
    UiInspect { target: String },
    #[serde(rename = "ui.find")]
    UiFind { target: String },
    #[serde(rename = "ui.click")]
    UiClick { target: String },
    #[serde(rename = "ui.fill")]
    UiFill { target: String, input_alias: String },
    #[serde(rename = "api.request")]
    ApiRequest {
        endpoint_id: String,
        method: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload_alias: Option<String>,
    },
    #[serde(rename = "db.query")]
    DbQuery {
        query_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        params_alias: Option<String>,
    },
    #[serde(rename = "test.run")]
    TestRun { suite_id: String },
    #[serde(rename = "rule.evaluate")]
    RuleEvaluate {
        rule_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_alias: Option<String>,
    },
}

impl Action {
    /// Validates that every action operand is a trusted-registry symbolic token.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::UiInspect { target } | Self::UiFind { target } | Self::UiClick { target } => {
                validate_token("action.target", target)
            }
            Self::UiFill {
                target,
                input_alias,
            } => {
                validate_token("action.target", target)?;
                validate_token("action.input_alias", input_alias)
            }
            Self::ApiRequest {
                endpoint_id,
                method,
                payload_alias,
            } => {
                validate_token("action.endpoint_id", endpoint_id)?;
                if !ALLOWED_HTTP_METHODS.contains(&method.as_str()) {
                    return Err(format!("disallowed HTTP method: {method}"));
                }
                if let Some(alias) = payload_alias {
                    validate_token("action.payload_alias", alias)?;
                }
                Ok(())
            }
            Self::DbQuery {
                query_id,
                params_alias,
            } => {
                validate_token("action.query_id", query_id)?;
                if let Some(alias) = params_alias {
                    validate_token("action.params_alias", alias)?;
                }
                Ok(())
            }
            Self::TestRun { suite_id } => validate_token("action.suite_id", suite_id),
            Self::RuleEvaluate {
                rule_id,
                input_alias,
            } => {
                validate_token("action.rule_id", rule_id)?;
                if let Some(alias) = input_alias {
                    validate_token("action.input_alias", alias)?;
                }
                Ok(())
            }
        }
    }
}

/// A single step within a `TestCase`, bound to a graph evidence SHA-256 node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestStep {
    pub id: String,
    pub evidence_node_id: String,
    pub action: Action,
}

impl TestStep {
    /// Validates step ID, 64-char lowercase hex evidence node ID, and action tokens.
    pub fn validate(&self) -> Result<(), String> {
        validate_token("step.id", &self.id)?;
        validate_hex_len("step.evidence_node_id", &self.evidence_node_id, &[64])?;
        self.action.validate()
    }
}

/// Top-level typed test plan with provenance bindings and ordered steps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestCase {
    pub schema_version: String,
    pub id: String,
    pub revision: String,
    pub bindings: Bindings,
    pub steps: Vec<TestStep>,
}

impl TestCase {
    /// Deserializes a `TestCase` from bounded JSON (<= 64 KiB) and validates it.
    pub fn from_json(input: &str) -> Result<Self, String> {
        if input.len() > MAX_JSON_BYTES {
            return Err(format!(
                "input size {} exceeds maximum {} bytes",
                input.len(),
                MAX_JSON_BYTES
            ));
        }
        let case: Self = serde_json::from_str(input).map_err(|e| e.to_string())?;
        case.validate()?;
        Ok(case)
    }

    /// Validates schema version, identifiers, bindings, step limits, and action tokens.
    pub fn validate(&self) -> Result<(), String> {
        if !ALLOWED_SCHEMA_VERSIONS.contains(&self.schema_version.as_str()) {
            return Err(format!(
                "unsupported schema_version: {}",
                self.schema_version
            ));
        }
        validate_token("id", &self.id)?;
        validate_token("revision", &self.revision)?;
        self.bindings.validate()?;

        if self.steps.is_empty() {
            return Err("test case must contain at least one step".to_string());
        }
        if self.steps.len() > MAX_STEPS {
            return Err(format!(
                "step count {} exceeds maximum {MAX_STEPS}",
                self.steps.len()
            ));
        }

        let mut seen_ids = HashSet::with_capacity(self.steps.len());
        for step in &self.steps {
            step.validate()?;
            if !seen_ids.insert(step.id.as_str()) {
                return Err(format!("duplicate step id: {}", step.id));
            }
        }
        Ok(())
    }

    /// Serializes the validated `TestCase` into canonical JSON bytes.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        serde_json::to_vec(self).map_err(|e| e.to_string())
    }

    /// Computes the SHA-256 hex digest over the canonical JSON representation.
    pub fn digest(&self) -> Result<String, String> {
        let bytes = self.canonical_bytes()?;
        Ok(sha256(&bytes))
    }
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-')
}

fn validate_token(field: &str, value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > MAX_TOKEN_LEN {
        return Err(format!("{field}: length must be 1..={MAX_TOKEN_LEN}"));
    }
    if value.contains("..") || !value.bytes().all(is_token_byte) {
        return Err(format!("{field}: must match [A-Za-z0-9_.:-]+ without '..'"));
    }
    Ok(())
}

fn validate_story_id(field: &str, value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > MAX_TOKEN_LEN {
        return Err(format!("{field}: length must be 1..={MAX_TOKEN_LEN}"));
    }
    let slashes = value.bytes().filter(|&b| b == b'/').count();
    if slashes > 1 || value.starts_with('/') || value.ends_with('/') || value.contains("..") {
        return Err(format!("{field}: invalid namespaced story_id"));
    }
    if !value.bytes().all(|b| is_token_byte(b) || b == b'/') {
        return Err(format!("{field}: contains disallowed characters"));
    }
    Ok(())
}

fn validate_hex_len(field: &str, value: &str, allowed_lens: &[usize]) -> Result<(), String> {
    if !allowed_lens.contains(&value.len())
        || !value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(format!(
            "{field}: must be lowercase hex of length {:?}",
            allowed_lens
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(ch: char, len: usize) -> String {
        std::iter::repeat_n(ch, len).collect()
    }

    fn sample_bindings() -> Bindings {
        Bindings {
            source_revision: hex('a', 40),
            graph_revision: hex('b', 64),
            story_id: "checkout/STORY-123".to_string(),
            rule_id: "RULE:456".to_string(),
            ba_version: "ba-2026.1".to_string(),
            approved_rule_hash: hex('c', 64),
            fixture_hash: hex('d', 64),
            environment: "staging".to_string(),
        }
    }

    fn sample_step(idx: usize, action: Action) -> TestStep {
        TestStep {
            id: format!("step-{idx}"),
            evidence_node_id: hex('e', 64),
            action,
        }
    }

    fn sample_test_case() -> TestCase {
        TestCase {
            schema_version: "1.0".to_string(),
            id: "tc-checkout-001".to_string(),
            revision: "1".to_string(),
            bindings: sample_bindings(),
            steps: vec![
                sample_step(
                    1,
                    Action::UiInspect {
                        target: "checkout.form".into(),
                    },
                ),
                sample_step(
                    2,
                    Action::UiFind {
                        target: "email.input".into(),
                    },
                ),
                sample_step(
                    3,
                    Action::UiFill {
                        target: "email.input".into(),
                        input_alias: "fixture.valid_email".into(),
                    },
                ),
                sample_step(
                    4,
                    Action::UiClick {
                        target: "submit.btn".into(),
                    },
                ),
                sample_step(
                    5,
                    Action::ApiRequest {
                        endpoint_id: "orders.create".into(),
                        method: "POST".into(),
                        payload_alias: Some("fixture.order_payload".into()),
                    },
                ),
                sample_step(
                    6,
                    Action::DbQuery {
                        query_id: "orders.by_id".into(),
                        params_alias: Some("fixture.order_lookup".into()),
                    },
                ),
                sample_step(
                    7,
                    Action::TestRun {
                        suite_id: "smoke.checkout".into(),
                    },
                ),
                sample_step(
                    8,
                    Action::RuleEvaluate {
                        rule_id: "RULE:456".into(),
                        input_alias: Some("fixture.rule_ctx".into()),
                    },
                ),
            ],
        }
    }

    #[test]
    fn valid_roundtrip_source_rev_40_or_64_and_digest_changes() {
        let mut tc = sample_test_case();
        let d1 = tc.digest().expect("40-char source_revision valid");
        let parsed = TestCase::from_json(&serde_json::to_string(&tc).unwrap()).unwrap();
        assert_eq!(tc, parsed);
        assert_eq!(d1, parsed.digest().unwrap());

        tc.bindings.source_revision = hex('f', 64);
        let d2 = tc.digest().expect("64-char source_revision valid");
        assert_ne!(d1, d2);
    }

    #[test]
    fn rejects_unknown_fields_disallowed_ops_and_oversized_json() {
        let mut val = serde_json::to_value(sample_test_case()).unwrap();
        val.as_object_mut()
            .unwrap()
            .insert("extra".into(), true.into());
        assert!(TestCase::from_json(&val.to_string()).is_err());

        let bad_op = serde_json::json!({
            "schema_version": "1.0", "id": "tc-1", "revision": "1",
            "bindings": sample_bindings(),
            "steps": [{"id": "s1", "evidence_node_id": hex('e', 64), "action": {"op": "shell.exec", "cmd": "ls"}}]
        });
        assert!(TestCase::from_json(&bad_op.to_string()).is_err());

        let huge = " ".repeat(MAX_JSON_BYTES + 1);
        assert!(TestCase::from_json(&huge).is_err());
    }

    #[test]
    fn rejects_invalid_hashes_revisions_story_ids_and_evidence_ids() {
        let mut tc = sample_test_case();
        tc.bindings.source_revision = hex('a', 32);
        assert!(tc.validate().is_err());

        let mut tc = sample_test_case();
        tc.bindings.graph_revision = hex('b', 40);
        assert!(tc.validate().is_err());

        let mut tc = sample_test_case();
        tc.bindings.story_id = "a/b/c".into();
        assert!(tc.validate().is_err());
        tc.bindings.story_id = "a/../b".into();
        assert!(tc.validate().is_err());

        let mut tc = sample_test_case();
        tc.steps[0].evidence_node_id = "ev-node-1".into();
        assert!(tc.validate().is_err());
    }

    #[test]
    fn rejects_empty_duplicate_overlimit_and_non_symbolic_targets() {
        let mut empty = sample_test_case();
        empty.steps.clear();
        assert!(empty.validate().is_err());

        let mut dup = sample_test_case();
        dup.steps[1].id = dup.steps[0].id.clone();
        assert!(dup.validate().is_err());

        let mut over = sample_test_case();
        over.steps = (0..=MAX_STEPS)
            .map(|i| {
                sample_step(
                    i,
                    Action::UiInspect {
                        target: "panel".into(),
                    },
                )
            })
            .collect();
        assert!(over.validate().is_err());

        for bad in [
            "https://example.com",
            "SELECT * FROM t",
            "./run.sh",
            "a..b",
            "a b",
        ] {
            let mut tc = sample_test_case();
            tc.steps[0].action = Action::UiInspect { target: bad.into() };
            assert!(tc.validate().is_err(), "should reject {bad}");
        }
    }
}
