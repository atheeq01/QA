use serde::{Deserialize, Serialize};
use std::fmt;

/// Current JSON schema version for S12 GitOps contracts.
pub const GITOPS_SCHEMA_VERSION: u32 = 1;

/// Typed reason explaining why a repository or hosted PR/MR target is unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    /// Repository, ref, commit, or PR/MR was not found.
    NotFound,
    /// Access was denied, authentication was required, or the target is private/unapproved.
    DeniedOrPrivate,
    /// Network, DNS, or TLS transport failure occurred.
    Network,
    /// Repository, ref history, or response payload is empty.
    Empty,
    /// Repository size, diff inventory, payload size, or execution time exceeded bounds.
    TooLarge,
    /// Protocol, host, ref format, or operation is unsupported.
    Unsupported,
    /// Failure could not be reliably classified into a more specific reason.
    Unknown,
}

/// Structured report emitted whenever a GitOps inspection cannot complete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnavailableReport {
    pub schema_version: u32,
    pub target_id: String,
    pub reason: UnavailableReason,
    pub detail: String,
    pub raw_exit_code: Option<i32>,
    pub timed_out: bool,
    pub observed_bytes: Option<u64>,
}

impl UnavailableReport {
    /// Constructs a new `UnavailableReport` with the current schema version.
    pub fn new(
        target_id: impl Into<String>,
        reason: UnavailableReason,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            schema_version: GITOPS_SCHEMA_VERSION,
            target_id: target_id.into(),
            reason,
            detail: truncate_detail(&detail.into(), 512),
            raw_exit_code: None,
            timed_out: false,
            observed_bytes: None,
        }
    }

    /// Attaches process exit code metadata.
    pub fn with_exit_code(mut self, code: Option<i32>) -> Self {
        self.raw_exit_code = code;
        self
    }

    /// Marks the report as having timed out.
    pub fn with_timed_out(mut self, timed_out: bool) -> Self {
        self.timed_out = timed_out;
        self
    }

    /// Attaches an observed byte count (e.g., clone size or payload size).
    pub fn with_observed_bytes(mut self, bytes: Option<u64>) -> Self {
        self.observed_bytes = bytes;
        self
    }
}

impl fmt::Display for UnavailableReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {:?}: {}", self.target_id, self.reason, self.detail)
    }
}

impl std::error::Error for UnavailableReport {}

/// Serializable top-level outcome wrapper for CLI/JSON integration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GitOpsOutcome<T> {
    Available { data: T },
    Unavailable { report: UnavailableReport },
}

impl<T> From<Result<T, UnavailableReport>> for GitOpsOutcome<T> {
    fn from(res: Result<T, UnavailableReport>) -> Self {
        match res {
            Ok(data) => Self::Available { data },
            Err(report) => Self::Unavailable { report },
        }
    }
}

/// Strict full 40-character hexadecimal Git object ID (normalized lowercase).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GitOid(String);

impl GitOid {
    /// Parses and validates a strict full 40-hex-character Git OID.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.len() != 40 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!(
                "expected strict 40-char hex OID, got length {}",
                trimmed.len()
            ));
        }
        Ok(Self(trimmed.to_ascii_lowercase()))
    }

    /// Returns the normalized lowercase OID string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GitOid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Validated Git reference name (branch, tag, or `HEAD`), rejecting option injection and unsafe sequences.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GitRef(String);

impl GitRef {
    /// Parses and validates a Git ref name.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > 256 {
            return Err("ref name must be 1..=256 characters".to_string());
        }
        if trimmed.starts_with('-') || trimmed.starts_with('/') || trimmed.ends_with('/') {
            return Err("ref name has invalid leading or trailing character".to_string());
        }
        if trimmed.ends_with(".lock") || trimmed.ends_with('.') {
            return Err("ref name has invalid suffix".to_string());
        }
        if trimmed.contains("..") || trimmed.contains("@{") || trimmed.contains("//") {
            return Err("ref name contains forbidden sequence".to_string());
        }
        let has_forbidden = trimmed.bytes().any(|b| {
            b <= 0x20 || b == 0x7f || matches!(b, b'\\' | b'~' | b'^' | b':' | b'?' | b'*' | b'[')
        });
        if has_forbidden {
            return Err("ref name contains forbidden control or glob character".to_string());
        }
        Ok(Self(trimmed.to_string()))
    }

    /// Returns the validated ref string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GitRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Selector for a commit or ref to inspect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevisionSpec {
    Oid(GitOid),
    Ref(GitRef),
}

impl RevisionSpec {
    /// Parses either a strict 40-char OID or a validated Git ref name.
    pub fn parse(raw: &str) -> Result<Self, String> {
        if let Ok(oid) = GitOid::parse(raw) {
            return Ok(Self::Oid(oid));
        }
        GitRef::parse(raw).map(Self::Ref)
    }

    /// Returns the revision string for passing to `git` after `--` or `--end-of-options`.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Oid(oid) => oid.as_str(),
            Self::Ref(r) => r.as_str(),
        }
    }
}

/// Normalized file change kind in a Git diff or hosted PR/MR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Unknown,
}

/// Single affected path entry in a diff inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffFileChange {
    pub path: String,
    pub old_path: Option<String>,
    pub status: DiffChangeKind,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub is_binary: bool,
}

/// Bounded read-only diff stat and affected-path inventory for a commit or ref range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffInventory {
    pub schema_version: u32,
    pub target_id: String,
    pub base_oid: Option<String>,
    pub head_oid: String,
    pub total_files: usize,
    pub total_additions: u64,
    pub total_deletions: u64,
    pub truncated: bool,
    pub files: Vec<DiffFileChange>,
}

/// Supported hosted Git providers for offline recorded-response normalization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostedProvider {
    GitHub,
    GitLab,
    AzureDevOps,
}

/// Normalized pull/merge request metadata and changed-file inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostedPrSnapshot {
    pub schema_version: u32,
    pub provider: HostedProvider,
    pub repo_slug: String,
    pub pr_id: u64,
    pub title: String,
    pub state: String,
    pub source_ref: String,
    pub target_ref: String,
    pub base_oid: Option<String>,
    pub head_oid: Option<String>,
    pub changed_files: Vec<DiffFileChange>,
    pub truncated: bool,
}

fn truncate_detail(s: &str, max_chars: usize) -> String {
    let sanitized: String = s
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    if sanitized.chars().count() <= max_chars {
        sanitized
    } else {
        let mut out: String = sanitized.chars().take(max_chars).collect();
        out.push_str("...");
        out
    }
}
