use super::cursor::{MAX_DELTA_BYTES, validate_safe_log_path};
use crate::observability::redact_log_line;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditExpectation {
    pub action: String,
    pub actor: String,
    pub resource_id: String,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub allowed_statuses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRecord {
    pub timestamp: Option<String>,
    pub actor: String,
    pub action: String,
    pub resource_id: String,
    pub status: String,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditVerificationReport {
    pub passed: bool,
    pub records_scanned: usize,
    pub malformed_lines: usize,
    pub matched_count: usize,
    pub missing_expectations: Vec<AuditExpectation>,
    pub secret_leak_violations: Vec<String>,
    pub truncated: bool,
}

/// Verifies that a target application's JSONL audit log contains all expected audit events
/// and contains zero unredacted secrets/PII in any record.
pub fn verify_audit_log(
    audit_path: &Path,
    expectations: &[AuditExpectation],
) -> Result<AuditVerificationReport, String> {
    let canonical = validate_safe_log_path(audit_path)?;
    let mut file = File::open(&canonical)
        .map_err(|e| format!("failed opening audit log '{}': {e}", canonical.display()))?;
    let total_len = file
        .metadata()
        .map_err(|e| format!("failed reading audit metadata: {e}"))?
        .len();
    let to_read = total_len.min(MAX_DELTA_BYTES as u64) as usize;
    let truncated = total_len > MAX_DELTA_BYTES as u64;

    let mut buf = vec![0u8; to_read];
    let mut read_total = 0usize;
    while read_total < to_read {
        let n = file
            .read(&mut buf[read_total..])
            .map_err(|e| format!("failed reading audit log: {e}"))?;
        if n == 0 {
            break;
        }
        read_total += n;
    }
    buf.truncate(read_total);
    let raw = String::from_utf8_lossy(&buf);

    let mut records = Vec::new();
    let mut malformed_lines = 0usize;
    let mut secret_leak_violations = Vec::new();

    for (idx, raw_line) in raw.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let (_, was_redacted) = redact_log_line(line);
        if was_redacted || contains_unredacted_secret(line).is_some() {
            secret_leak_violations.push(format!(
                "line {} contains unredacted secret/token material",
                idx + 1
            ));
        }
        match serde_json::from_str::<AuditRecord>(line) {
            Ok(rec) => records.push(rec),
            Err(_) => malformed_lines += 1,
        }
    }

    let mut matched_count = 0usize;
    let mut missing_expectations = Vec::new();

    for exp in expectations {
        let found = records.iter().any(|rec| {
            rec.action == exp.action
                && rec.actor == exp.actor
                && rec.resource_id == exp.resource_id
                && exp
                    .request_id
                    .as_deref()
                    .is_none_or(|rid| rec.request_id.as_deref() == Some(rid))
                && (exp.allowed_statuses.is_empty()
                    || exp
                        .allowed_statuses
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(&rec.status)))
        });
        if found {
            matched_count += 1;
        } else {
            missing_expectations.push(exp.clone());
        }
    }

    let passed = missing_expectations.is_empty()
        && secret_leak_violations.is_empty()
        && malformed_lines == 0;

    Ok(AuditVerificationReport {
        passed,
        records_scanned: records.len(),
        malformed_lines,
        matched_count,
        missing_expectations,
        secret_leak_violations,
        truncated,
    })
}

fn contains_unredacted_secret(line: &str) -> Option<&'static str> {
    if line.contains("-----BEGIN ")
        || line.contains("AIza")
        || line.contains("sk-")
        || line.contains("ghp_")
    {
        return Some("credential_prefix");
    }
    let lower = line.to_ascii_lowercase();
    if lower.contains("bearer ") {
        return Some("bearer_token");
    }
    for key in [
        "\"password\"",
        "\"secret\"",
        "\"api_key\"",
        "\"access_token\"",
        "\"authorization\"",
    ] {
        if let Some(pos) = lower.find(key) {
            let after = &lower[pos + key.len()..];
            if !after.contains("[redacted]") && !after.contains("***") {
                return Some("sensitive_json_field");
            }
        }
    }
    None
}
