use crate::gitops::types::{
    DiffChangeKind, DiffFileChange, GITOPS_SCHEMA_VERSION, GitOid, HostedPrSnapshot,
    HostedProvider, UnavailableReason, UnavailableReport,
};
use serde_json::Value;

/// Default maximum byte size accepted for a recorded hosted API JSON payload (2 MiB).
pub const DEFAULT_MAX_ADAPTER_PAYLOAD_BYTES: usize = 2 * 1024 * 1024;
/// Default maximum number of changed files retained from a hosted PR/MR payload.
pub const DEFAULT_MAX_ADAPTER_FILES: usize = 1_000;

/// Options controlling offline recorded-response parsing for hosted Git adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterParseBounds {
    pub max_payload_bytes: usize,
    pub max_files: usize,
}

impl Default for AdapterParseBounds {
    fn default() -> Self {
        Self {
            max_payload_bytes: DEFAULT_MAX_ADAPTER_PAYLOAD_BYTES,
            max_files: DEFAULT_MAX_ADAPTER_FILES,
        }
    }
}

/// Parses a recorded GitHub Pull Request JSON payload (and optional PR files JSON array)
/// into a normalized `HostedPrSnapshot`. Performs zero network I/O.
pub fn parse_github_pr(
    target_id: &str,
    repo_slug: &str,
    pr_json: &str,
    files_json: Option<&str>,
    bounds: AdapterParseBounds,
) -> Result<HostedPrSnapshot, UnavailableReport> {
    let root = parse_json_bounded(target_id, pr_json, bounds.max_payload_bytes)?;
    if let Some(err) = detect_api_error(target_id, &root, &["number"]) {
        return Err(err);
    }

    let pr_id = root
        .get("number")
        .and_then(Value::as_u64)
        .ok_or_else(|| missing_field(target_id, "GitHub PR 'number'"))?;
    let title = get_str(&root, "title").unwrap_or_default().to_string();
    let state = get_str(&root, "state").unwrap_or("unknown").to_string();

    let base_obj = root.get("base");
    let head_obj = root.get("head");
    let target_ref = base_obj
        .and_then(|v| get_str(v, "ref"))
        .unwrap_or_default()
        .to_string();
    let source_ref = head_obj
        .and_then(|v| get_str(v, "ref"))
        .unwrap_or_default()
        .to_string();
    let base_oid = base_obj
        .and_then(|v| get_str(v, "sha"))
        .and_then(normalize_oid);
    let head_oid = head_obj
        .and_then(|v| get_str(v, "sha"))
        .and_then(normalize_oid);

    let (changed_files, truncated) = match files_json {
        Some(raw_files) => {
            let files_val = parse_json_bounded(target_id, raw_files, bounds.max_payload_bytes)?;
            if let Some(err) = detect_api_error(target_id, &files_val, &[])
                && !files_val.is_array()
            {
                return Err(err);
            }
            let arr = files_val.as_array().ok_or_else(|| {
                UnavailableReport::new(
                    target_id,
                    UnavailableReason::Unknown,
                    "GitHub PR files payload is not a JSON array",
                )
            })?;
            collect_bounded_files(arr, bounds.max_files, parse_github_file)
        }
        None => (Vec::new(), false),
    };

    Ok(HostedPrSnapshot {
        schema_version: GITOPS_SCHEMA_VERSION,
        provider: HostedProvider::GitHub,
        repo_slug: repo_slug.to_string(),
        pr_id,
        title,
        state,
        source_ref,
        target_ref,
        base_oid,
        head_oid,
        changed_files,
        truncated,
    })
}

/// Parses a recorded GitLab Merge Request JSON payload (and optional MR changes JSON payload)
/// into a normalized `HostedPrSnapshot`. Performs zero network I/O.
pub fn parse_gitlab_mr(
    target_id: &str,
    repo_slug: &str,
    mr_json: &str,
    changes_json: Option<&str>,
    bounds: AdapterParseBounds,
) -> Result<HostedPrSnapshot, UnavailableReport> {
    let root = parse_json_bounded(target_id, mr_json, bounds.max_payload_bytes)?;
    if let Some(err) = detect_api_error(target_id, &root, &["iid"]) {
        return Err(err);
    }

    let pr_id = root
        .get("iid")
        .and_then(Value::as_u64)
        .ok_or_else(|| missing_field(target_id, "GitLab MR 'iid'"))?;
    let title = get_str(&root, "title").unwrap_or_default().to_string();
    let state = get_str(&root, "state").unwrap_or("unknown").to_string();
    let source_ref = get_str(&root, "source_branch")
        .unwrap_or_default()
        .to_string();
    let target_ref = get_str(&root, "target_branch")
        .unwrap_or_default()
        .to_string();

    let diff_refs = root.get("diff_refs");
    let base_oid = diff_refs
        .and_then(|v| get_str(v, "base_sha"))
        .and_then(normalize_oid);
    let head_oid = diff_refs
        .and_then(|v| get_str(v, "head_sha"))
        .and_then(normalize_oid);

    let (changed_files, truncated) = match changes_json {
        Some(raw_changes) => {
            let changes_val = parse_json_bounded(target_id, raw_changes, bounds.max_payload_bytes)?;
            if let Some(err) = detect_api_error(target_id, &changes_val, &["changes"]) {
                return Err(err);
            }
            let arr = changes_val
                .get("changes")
                .and_then(Value::as_array)
                .ok_or_else(|| missing_field(target_id, "GitLab MR 'changes' array"))?;
            collect_bounded_files(arr, bounds.max_files, parse_gitlab_change)
        }
        None => (Vec::new(), false),
    };

    Ok(HostedPrSnapshot {
        schema_version: GITOPS_SCHEMA_VERSION,
        provider: HostedProvider::GitLab,
        repo_slug: repo_slug.to_string(),
        pr_id,
        title,
        state,
        source_ref,
        target_ref,
        base_oid,
        head_oid,
        changed_files,
        truncated,
    })
}

/// Parses a recorded Azure DevOps Pull Request JSON payload (and optional iteration changes JSON)
/// into a normalized `HostedPrSnapshot`. Performs zero network I/O.
pub fn parse_azure_devops_pr(
    target_id: &str,
    repo_slug: &str,
    pr_json: &str,
    changes_json: Option<&str>,
    bounds: AdapterParseBounds,
) -> Result<HostedPrSnapshot, UnavailableReport> {
    let root = parse_json_bounded(target_id, pr_json, bounds.max_payload_bytes)?;
    if let Some(err) = detect_api_error(target_id, &root, &["pullRequestId"]) {
        return Err(err);
    }

    let pr_id = root
        .get("pullRequestId")
        .and_then(Value::as_u64)
        .ok_or_else(|| missing_field(target_id, "Azure DevOps 'pullRequestId'"))?;
    let title = get_str(&root, "title").unwrap_or_default().to_string();
    let state = get_str(&root, "status").unwrap_or("unknown").to_string();
    let source_ref = get_str(&root, "sourceRefName")
        .map(strip_refs_heads)
        .unwrap_or_default()
        .to_string();
    let target_ref = get_str(&root, "targetRefName")
        .map(strip_refs_heads)
        .unwrap_or_default()
        .to_string();

    let base_oid = root
        .get("lastMergeTargetCommit")
        .and_then(|v| get_str(v, "commitId"))
        .and_then(normalize_oid);
    let head_oid = root
        .get("lastMergeSourceCommit")
        .and_then(|v| get_str(v, "commitId"))
        .and_then(normalize_oid);

    let (changed_files, truncated) = match changes_json {
        Some(raw_changes) => {
            let changes_val = parse_json_bounded(target_id, raw_changes, bounds.max_payload_bytes)?;
            if let Some(err) = detect_api_error(target_id, &changes_val, &["changeEntries"]) {
                return Err(err);
            }
            let arr = changes_val
                .get("changeEntries")
                .and_then(Value::as_array)
                .ok_or_else(|| missing_field(target_id, "Azure DevOps 'changeEntries' array"))?;
            collect_bounded_files(arr, bounds.max_files, parse_ado_change)
        }
        None => (Vec::new(), false),
    };

    Ok(HostedPrSnapshot {
        schema_version: GITOPS_SCHEMA_VERSION,
        provider: HostedProvider::AzureDevOps,
        repo_slug: repo_slug.to_string(),
        pr_id,
        title,
        state,
        source_ref,
        target_ref,
        base_oid,
        head_oid,
        changed_files,
        truncated,
    })
}

fn parse_json_bounded(
    target_id: &str,
    raw: &str,
    max_bytes: usize,
) -> Result<Value, UnavailableReport> {
    if raw.len() > max_bytes {
        return Err(UnavailableReport::new(
            target_id,
            UnavailableReason::TooLarge,
            format!(
                "recorded API payload ({} bytes) exceeded cap ({max_bytes} bytes)",
                raw.len()
            ),
        )
        .with_observed_bytes(Some(raw.len() as u64)));
    }
    if raw.trim().is_empty() {
        return Err(UnavailableReport::new(
            target_id,
            UnavailableReason::Empty,
            "recorded API payload is empty",
        ));
    }
    serde_json::from_str(raw).map_err(|err| {
        UnavailableReport::new(
            target_id,
            UnavailableReason::Unknown,
            format!("invalid JSON in recorded API payload: {err}"),
        )
    })
}

fn detect_api_error(
    target_id: &str,
    val: &Value,
    expected_primary_keys: &[&str],
) -> Option<UnavailableReport> {
    let obj = val.as_object()?;
    if expected_primary_keys.iter().any(|k| obj.contains_key(*k)) {
        return None;
    }

    let msg = obj
        .get("message")
        .or_else(|| obj.get("error"))
        .or_else(|| obj.get("error_description"))
        .and_then(Value::as_str);
    let type_key = obj.get("typeKey").and_then(Value::as_str).unwrap_or("");
    let combined = match msg {
        Some(m) => format!("{type_key} {m}"),
        None if !type_key.is_empty() => type_key.to_string(),
        None => return None,
    };

    let lower = combined.to_ascii_lowercase();
    let reason = if lower.contains("not found")
        || lower.contains("404")
        || lower.contains("does not exist")
        || lower.contains("tf401180")
    {
        UnavailableReason::NotFound
    } else if lower.contains("bad credentials")
        || lower.contains("unauthorized")
        || lower.contains("forbidden")
        || lower.contains("resource not accessible")
        || lower.contains("accessdenied")
        || lower.contains("401")
        || lower.contains("403")
        || lower.contains("tf400813")
    {
        UnavailableReason::DeniedOrPrivate
    } else if lower.contains("rate limit") || lower.contains("too large") || lower.contains("413") {
        UnavailableReason::TooLarge
    } else if lower.contains("unsupported") {
        UnavailableReason::Unsupported
    } else {
        UnavailableReason::Unknown
    };

    Some(UnavailableReport::new(
        target_id,
        reason,
        format!("hosted API error payload: {}", combined.trim()),
    ))
}

fn collect_bounded_files(
    arr: &[Value],
    max_files: usize,
    parser: fn(&Value) -> Option<DiffFileChange>,
) -> (Vec<DiffFileChange>, bool) {
    let mut out = Vec::with_capacity(arr.len().min(max_files));
    let mut truncated = false;
    for item in arr {
        let Some(change) = parser(item) else {
            continue;
        };
        if out.len() < max_files {
            out.push(change);
        } else {
            truncated = true;
            break;
        }
    }
    (out, truncated)
}

fn parse_github_file(val: &Value) -> Option<DiffFileChange> {
    let path = get_str(val, "filename")?.to_string();
    let old_path = get_str(val, "previous_filename").map(str::to_string);
    let status = match get_str(val, "status").unwrap_or("") {
        "added" => DiffChangeKind::Added,
        "modified" | "changed" => DiffChangeKind::Modified,
        "removed" => DiffChangeKind::Deleted,
        "renamed" => DiffChangeKind::Renamed,
        "copied" => DiffChangeKind::Copied,
        _ => DiffChangeKind::Unknown,
    };
    let additions = val.get("additions").and_then(Value::as_u64);
    let deletions = val.get("deletions").and_then(Value::as_u64);
    Some(DiffFileChange {
        path,
        old_path,
        status,
        additions,
        deletions,
        is_binary: false,
    })
}

fn parse_gitlab_change(val: &Value) -> Option<DiffFileChange> {
    let path = get_str(val, "new_path")
        .or_else(|| get_str(val, "old_path"))?
        .to_string();
    let old_path = get_str(val, "old_path")
        .filter(|old| *old != path.as_str())
        .map(str::to_string);
    let status = if val.get("new_file").and_then(Value::as_bool) == Some(true) {
        DiffChangeKind::Added
    } else if val.get("deleted_file").and_then(Value::as_bool) == Some(true) {
        DiffChangeKind::Deleted
    } else if val.get("renamed_file").and_then(Value::as_bool) == Some(true) {
        DiffChangeKind::Renamed
    } else {
        DiffChangeKind::Modified
    };
    Some(DiffFileChange {
        path,
        old_path,
        status,
        additions: None,
        deletions: None,
        is_binary: false,
    })
}

fn parse_ado_change(val: &Value) -> Option<DiffFileChange> {
    let raw_path = val.get("item").and_then(|item| get_str(item, "path"))?;
    let path = raw_path.strip_prefix('/').unwrap_or(raw_path).to_string();
    let old_path =
        get_str(val, "sourceServerItem").map(|s| s.strip_prefix('/').unwrap_or(s).to_string());
    let change_type = get_str(val, "changeType")
        .unwrap_or("")
        .to_ascii_lowercase();
    let status = if change_type.contains("add") {
        DiffChangeKind::Added
    } else if change_type.contains("delete") {
        DiffChangeKind::Deleted
    } else if change_type.contains("rename") {
        DiffChangeKind::Renamed
    } else if change_type.contains("edit") {
        DiffChangeKind::Modified
    } else {
        DiffChangeKind::Unknown
    };
    Some(DiffFileChange {
        path,
        old_path,
        status,
        additions: None,
        deletions: None,
        is_binary: false,
    })
}

fn get_str<'a>(val: &'a Value, key: &str) -> Option<&'a str> {
    val.get(key).and_then(Value::as_str)
}

fn normalize_oid(raw: &str) -> Option<String> {
    GitOid::parse(raw).ok().map(|o| o.as_str().to_string())
}

fn strip_refs_heads(r: &str) -> &str {
    r.strip_prefix("refs/heads/").unwrap_or(r)
}

fn missing_field(target_id: &str, field: &str) -> UnavailableReport {
    UnavailableReport::new(
        target_id,
        UnavailableReason::Unknown,
        format!("recorded API payload missing {field}"),
    )
}
