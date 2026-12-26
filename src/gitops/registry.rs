use crate::gitops::types::{UnavailableReason, UnavailableReport};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// Approved read-only Git target kind. Arbitrary endpoints from models are never accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovedTargetKind {
    /// Operator-approved local bare or synthetic repository path.
    LocalRepo { path: PathBuf },
    /// Operator-approved public HTTPS GitHub repository (`https://github.com/<owner>/<repo>.git`).
    PublicGitHubHttps { owner: String, repo: String },
}

/// Named entry in the approved GitOps target registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedGitTarget {
    pub id: String,
    pub kind: ApprovedTargetKind,
}

impl ApprovedGitTarget {
    /// Returns the exact clone source string to pass to `git clone`.
    pub fn clone_source(&self) -> String {
        match &self.kind {
            ApprovedTargetKind::LocalRepo { path } => git_path(path),
            ApprovedTargetKind::PublicGitHubHttps { owner, repo } => {
                format!("https://github.com/{owner}/{repo}.git")
            }
        }
    }

    /// Returns the allowed `GIT_ALLOW_PROTOCOL` value for this target.
    pub fn allowed_protocol(&self) -> &'static str {
        match &self.kind {
            ApprovedTargetKind::LocalRepo { .. } => "file",
            ApprovedTargetKind::PublicGitHubHttps { .. } => "https",
        }
    }
}

pub(crate) fn git_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
}

/// Fixed registry of operator-approved local and public HTTPS GitHub repositories.
#[derive(Debug, Clone, Default)]
pub struct GitTargetRegistry {
    targets: BTreeMap<String, ApprovedGitTarget>,
}

impl GitTargetRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self {
            targets: BTreeMap::new(),
        }
    }

    /// Creates the default approved registry containing the fixed public GitHub trial target.
    pub fn default_approved() -> Self {
        let mut reg = Self::new();
        // Fixed operator-approved public HTTPS GitHub target (no model-supplied URLs).
        let _ = reg.register_public_github("github-octocat-hello-world", "octocat", "Hello-World");
        reg
    }

    /// Registers an approved local repository path after validating it has no traversal segments.
    pub fn register_local_repo(
        &mut self,
        id: impl Into<String>,
        path: impl AsRef<Path>,
    ) -> Result<(), UnavailableReport> {
        let id = validate_target_id(id.into())?;
        let p = path.as_ref();
        if p.as_os_str().is_empty() || p.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(UnavailableReport::new(
                id,
                UnavailableReason::Unsupported,
                "local repository path must be non-empty and free of '..' traversal",
            ));
        }
        self.targets.insert(
            id.clone(),
            ApprovedGitTarget {
                id,
                kind: ApprovedTargetKind::LocalRepo {
                    path: p.to_path_buf(),
                },
            },
        );
        Ok(())
    }

    /// Registers an approved public HTTPS GitHub repository (`owner/repo`).
    pub fn register_public_github(
        &mut self,
        id: impl Into<String>,
        owner: &str,
        repo: &str,
    ) -> Result<(), UnavailableReport> {
        let id = validate_target_id(id.into())?;
        if !is_valid_github_segment(owner) || !is_valid_github_segment(repo) {
            return Err(UnavailableReport::new(
                id,
                UnavailableReason::Unsupported,
                "invalid GitHub owner or repository slug",
            ));
        }
        self.targets.insert(
            id.clone(),
            ApprovedGitTarget {
                id,
                kind: ApprovedTargetKind::PublicGitHubHttps {
                    owner: owner.to_string(),
                    repo: repo.to_string(),
                },
            },
        );
        Ok(())
    }

    /// Resolves a registered target ID. Unregistered IDs fail closed with `DeniedOrPrivate`.
    pub fn resolve(&self, target_id: &str) -> Result<&ApprovedGitTarget, UnavailableReport> {
        self.targets.get(target_id).ok_or_else(|| {
            UnavailableReport::new(
                target_id,
                UnavailableReason::DeniedOrPrivate,
                "target is not in the approved GitOps registry",
            )
        })
    }

    /// Rejects any arbitrary endpoint or URL supplied by a model or untrusted caller.
    pub fn reject_arbitrary_endpoint(&self, raw_endpoint: &str) -> UnavailableReport {
        let trimmed = raw_endpoint.trim();
        let lower = trimmed.to_ascii_lowercase();
        let reason = if lower.starts_with("ssh://")
            || lower.starts_with("git://")
            || lower.starts_with("http://")
            || lower.starts_with("git@")
            || lower.starts_with("ext::")
        {
            UnavailableReason::Unsupported
        } else {
            UnavailableReason::DeniedOrPrivate
        };
        UnavailableReport::new(
            "unregistered-endpoint",
            reason,
            "arbitrary Git endpoints are denied; only approved registry targets are permitted",
        )
    }
}

fn validate_target_id(id: String) -> Result<String, UnavailableReport> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !valid {
        return Err(UnavailableReport::new(
            id,
            UnavailableReason::Unsupported,
            "target_id must be 1..=64 ASCII alphanumeric, '-' or '_' characters",
        ));
    }
    Ok(id)
}

fn is_valid_github_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s != "."
        && s != ".."
        && !s.ends_with(".git")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
