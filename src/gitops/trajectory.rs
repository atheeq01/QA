use crate::gitops::func_diff::{
    self, FunctionChangeKind, FunctionDiffEntry, FunctionDiffReport, FunctionVisibility,
    normalize_repo_rel_path, run_sanitized_git,
};
use crate::gitops::types::{GITOPS_SCHEMA_VERSION, GitOid};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

const MAX_LOG_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_HOTSPOT_FILES: usize = 20;
const MAX_CROSS_AUTHOR_FILES: usize = 20;
const MAX_PR_COCHANGE_SEEDS: usize = 50;

/// File with high commit frequency and line churn in recent history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotspotFile {
    pub path: String,
    pub commit_count: usize,
    pub lines_added: u64,
    pub lines_deleted: u64,
    pub lines_churned: u64,
    pub distinct_authors: usize,
}

/// File modified by multiple distinct authors across the inspected commit window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossAuthorFile {
    pub path: String,
    pub author_count: usize,
    pub authors: Vec<String>,
    pub commit_count: usize,
}

/// Commit exceeding size thresholds (`> 400` churned lines or `> 15` changed files).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LargeCommitEntry {
    pub oid: String,
    pub author: String,
    pub subject: String,
    pub files_changed: usize,
    pub lines_churned: u64,
}

/// Read-only commit trajectory and churn risk report for a local Git repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrajectoryReport {
    pub schema_version: u32,
    pub max_commits: usize,
    pub total_commits: usize,
    pub fixup_or_revert_commits: usize,
    pub churn_ratio_bps: u32,
    pub hotspot_files: Vec<HotspotFile>,
    pub cross_author_files: Vec<CrossAuthorFile>,
    pub large_commits: Vec<LargeCommitEntry>,
    pub risk_level: String,
}

/// Historical co-change coupling entry relative to a target repository path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoChangeEntry {
    pub path: String,
    pub together_count: usize,
    pub target_commits: usize,
    pub coupling_pct: u32,
}

/// Companion file with high historical co-change coupling that was omitted from a diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingCompanion {
    pub changed_path: String,
    pub companion_path: String,
    pub together_count: usize,
    pub target_commits: usize,
    pub coupling_pct: u32,
}

/// Individual finding contributing to a PR readiness verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrReadinessFinding {
    pub severity: String,
    pub category: String,
    pub path: String,
    pub symbol: Option<String>,
    pub message: String,
}

/// Combined AST function-diff, complexity-delta, and co-change PR readiness report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrReadinessReport {
    pub schema_version: u32,
    pub base_oid: String,
    pub head_oid: String,
    pub verdict: String,
    pub summary_markdown: String,
    pub findings: Vec<PrReadinessFinding>,
    pub missing_companions: Vec<MissingCompanion>,
    pub high_complexity_functions: Vec<FunctionDiffEntry>,
    pub function_diff: FunctionDiffReport,
}

#[derive(Debug)]
struct ParsedLogCommit {
    oid: String,
    author: String,
    subject: String,
    authored_at: String,
    file_stats: BTreeMap<String, (u64, u64)>,
}

fn parse_git_numstat_log(
    repo_dir: &Path,
    max_commits: usize,
) -> Result<Vec<ParsedLogCommit>, String> {
    parse_revision_log(repo_dir, max_commits, None)
}

fn parse_revision_log(
    repo_dir: &Path,
    max_commits: usize,
    range: Option<String>,
) -> Result<Vec<ParsedLogCommit>, String> {
    let clamped = max_commits.clamp(1, 200);
    let mut args = vec![
        "-c".to_string(),
        "core.hooksPath=NUL".to_string(),
        "-c".to_string(),
        "submodule.recurse=false".to_string(),
        "log".to_string(),
        "--no-ext-diff".to_string(),
        "--no-textconv".to_string(),
        format!("-n{clamped}"),
        "--no-renames".to_string(),
        "--numstat".to_string(),
        "--format=%x1e%H%x1f%an <%ae>%x1f%aI%x1f%s".to_string(),
    ];
    if let Some(range) = range {
        args.push(range);
        args.push("--".into());
    }

    let out = run_sanitized_git(repo_dir, &args, MAX_LOG_OUTPUT_BYTES)?;
    if out.stdout_exceeded {
        return Err("git log output exceeded safety bound".to_string());
    }
    if out.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git log failed: {}", stderr.trim()));
    }

    let raw = String::from_utf8_lossy(&out.stdout);
    let mut commits = Vec::new();

    for chunk in raw.split('\x1e') {
        let trimmed = chunk.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut lines = trimmed.lines();
        let Some(header) = lines.next() else {
            continue;
        };
        let mut header_parts = header.splitn(4, '\x1f');
        let (Some(oid), Some(author), Some(authored_at), Some(subject)) = (
            header_parts.next(),
            header_parts.next(),
            header_parts.next(),
            header_parts.next(),
        ) else {
            continue;
        };

        let mut file_stats: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for line in lines {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() {
                continue;
            }
            let mut parts = line.splitn(3, '\t');
            let (Some(add_s), Some(del_s), Some(raw_path)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let Ok(norm_path) = normalize_repo_rel_path(raw_path) else {
                continue;
            };
            let added = if add_s == "-" {
                0
            } else {
                add_s.parse::<u64>().unwrap_or(0)
            };
            let deleted = if del_s == "-" {
                0
            } else {
                del_s.parse::<u64>().unwrap_or(0)
            };
            let entry = file_stats.entry(norm_path).or_insert((0, 0));
            entry.0 = entry.0.saturating_add(added);
            entry.1 = entry.1.saturating_add(deleted);
        }

        commits.push(ParsedLogCommit {
            oid: oid.trim().to_string(),
            author: author.trim().to_string(),
            subject: subject.trim().to_string(),
            authored_at: authored_at.trim().to_string(),
            file_stats,
        });
    }

    Ok(commits)
}

#[derive(Serialize)]
pub struct CommitInComparison {
    pub oid: String,
    pub author: String,
    pub authored_at: String,
    pub subject: String,
    pub side: &'static str,
    pub files: BTreeMap<String, (u64, u64)>,
}

pub fn commits_in_comparison(
    repo: &Path,
    base: &str,
    head: &str,
) -> Result<Vec<CommitInComparison>, String> {
    let base = GitOid::parse(base)?;
    let head = GitOid::parse(head)?;
    let mut result = Vec::new();
    for (older, newer, side) in [(&base, &head, "head"), (&head, &base, "base")] {
        let range = format!("{}..{}", older.as_str(), newer.as_str());
        let commits = parse_revision_log(repo, 101, Some(range))?;
        result.extend(commits.into_iter().map(|commit| CommitInComparison {
            oid: commit.oid,
            author: commit.author,
            authored_at: commit.authored_at,
            subject: commit.subject,
            side,
            files: commit.file_stats,
        }));
    }
    Ok(result)
}

pub fn patch_in_comparison(repo: &Path, base: &str, head: &str) -> Result<(String, bool), String> {
    let base = GitOid::parse(base)?;
    let head = GitOid::parse(head)?;
    let args = [
        "-c",
        "core.hooksPath=NUL",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--unified=3",
        base.as_str(),
        head.as_str(),
        "--",
    ]
    .map(str::to_owned);
    let output = run_sanitized_git(repo, &args, 256 * 1024)?;
    if output.exit_code != Some(0) && !output.stdout_exceeded {
        return Err(format!(
            "git diff failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok((
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.stdout_exceeded,
    ))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitGraphNode {
    pub oid: String,
    pub parents: Vec<String>,
    pub refs: Vec<String>,
    pub author: String,
    pub authored_at: String,
    pub subject: String,
}

/// Returns up to `max_commits.clamp(1, 200)` commits across all branches in topological order
/// with parent OIDs and ref decorations for rendering a branch/commit graph.
pub fn commit_graph(repo: &Path, max_commits: usize) -> Result<Vec<CommitGraphNode>, String> {
    let limit = max_commits.clamp(1, 200);
    let args = [
        "-c",
        "core.hooksPath=NUL",
        "log",
        "--all",
        "--topo-order",
        "--decorate=short",
        "-n",
        &limit.to_string(),
        "--format=%H%x00%P%x00%D%x00%an%x00%aI%x00%s",
    ]
    .map(str::to_owned);
    let output = run_sanitized_git(repo, &args, 256 * 1024)?;
    if output.exit_code != Some(0) && !output.stdout_exceeded {
        return Err(format!(
            "git log --all failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut nodes = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\x00').collect();
        if parts.len() < 6 {
            continue;
        }
        let Ok(oid) = GitOid::parse(parts[0].trim()) else {
            continue;
        };
        let parents = parts[1]
            .split_whitespace()
            .filter_map(|p| GitOid::parse(p).ok().map(|g| g.as_str().to_owned()))
            .collect();
        let refs = parts[2]
            .split(',')
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(str::to_owned)
            .collect();
        nodes.push(CommitGraphNode {
            oid: oid.as_str().to_owned(),
            parents,
            refs,
            author: parts[3].trim().to_owned(),
            authored_at: parts[4].trim().to_owned(),
            subject: parts[5..].join(" ").trim().to_owned(),
        });
    }
    Ok(nodes)
}

/// Returns the unified patch for a single commit (including root commits) bounded to 256 KiB.
pub fn commit_patch(repo: &Path, oid: &str) -> Result<(String, bool), String> {
    let oid = GitOid::parse(oid)?;
    let args = [
        "-c",
        "core.hooksPath=NUL",
        "show",
        "--format=",
        "--patch",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--unified=3",
        oid.as_str(),
        "--",
    ]
    .map(str::to_owned);
    let output = run_sanitized_git(repo, &args, 256 * 1024)?;
    if output.exit_code != Some(0) && !output.stdout_exceeded {
        return Err(format!(
            "git show failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok((
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.stdout_exceeded,
    ))
}

fn is_churn_subject(subject: &str) -> bool {
    let lower = subject.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    for prefix in [
        "fix:", "fix(", "fix!", "fixup!", "squash!", "revert:", "revert ", "revert\"", "hotfix:",
        "hotfix(", "wip:", "wip ",
    ] {
        if lower.starts_with(prefix) {
            return true;
        }
    }

    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .any(|tok| {
            matches!(
                tok,
                "fix" | "fixup" | "revert" | "reverted" | "hotfix" | "wip"
            )
        })
}

/// Inspects up to `max_commits.clamp(1, 200)` recent commits in `repo_dir` to quantify
/// churn ratio, file hotspots, cross-author contention, oversized commits, and trajectory risk.
pub fn analyze_commit_trajectory(
    repo_dir: &Path,
    max_commits: usize,
) -> Result<TrajectoryReport, String> {
    let clamped = max_commits.clamp(1, 200);
    let commits = parse_git_numstat_log(repo_dir, clamped)?;

    let total_commits = commits.len();
    let mut fixup_or_revert_commits = 0usize;
    let mut large_commits = Vec::new();

    // path -> (commit_count, added, deleted, authors)
    let mut per_file: BTreeMap<String, (usize, u64, u64, BTreeSet<String>)> = BTreeMap::new();

    for c in &commits {
        if is_churn_subject(&c.subject) {
            fixup_or_revert_commits += 1;
        }

        let files_changed = c.file_stats.len();
        let mut commit_churn = 0u64;
        for (path, &(added, deleted)) in &c.file_stats {
            let churn = added.saturating_add(deleted);
            commit_churn = commit_churn.saturating_add(churn);

            let slot = per_file
                .entry(path.clone())
                .or_insert_with(|| (0, 0, 0, BTreeSet::new()));
            slot.0 += 1;
            slot.1 = slot.1.saturating_add(added);
            slot.2 = slot.2.saturating_add(deleted);
            slot.3.insert(c.author.clone());
        }

        if commit_churn > 400 || files_changed > 15 {
            large_commits.push(LargeCommitEntry {
                oid: c.oid.clone(),
                author: c.author.clone(),
                subject: c.subject.clone(),
                files_changed,
                lines_churned: commit_churn,
            });
        }
    }

    let churn_ratio_bps = if total_commits == 0 {
        0
    } else {
        ((fixup_or_revert_commits as u64 * 10_000) / total_commits as u64) as u32
    };

    let mut hotspot_files: Vec<HotspotFile> = per_file
        .iter()
        .map(|(path, (count, added, deleted, authors))| HotspotFile {
            path: path.clone(),
            commit_count: *count,
            lines_added: *added,
            lines_deleted: *deleted,
            lines_churned: added.saturating_add(*deleted),
            distinct_authors: authors.len(),
        })
        .collect();
    hotspot_files.sort_by(|a, b| {
        b.commit_count
            .cmp(&a.commit_count)
            .then_with(|| b.lines_churned.cmp(&a.lines_churned))
            .then_with(|| a.path.cmp(&b.path))
    });
    hotspot_files.truncate(MAX_HOTSPOT_FILES);

    let mut cross_author_files: Vec<CrossAuthorFile> = per_file
        .into_iter()
        .filter(|(_, (_, _, _, authors))| authors.len() >= 2)
        .map(|(path, (count, _, _, authors))| CrossAuthorFile {
            path,
            author_count: authors.len(),
            authors: authors.into_iter().collect(),
            commit_count: count,
        })
        .collect();
    cross_author_files.sort_by(|a, b| {
        b.author_count
            .cmp(&a.author_count)
            .then_with(|| b.commit_count.cmp(&a.commit_count))
            .then_with(|| a.path.cmp(&b.path))
    });
    cross_author_files.truncate(MAX_CROSS_AUTHOR_FILES);

    let has_severe_hotspot = hotspot_files
        .iter()
        .any(|h| h.commit_count >= 6 && h.distinct_authors >= 3);
    let risk_level = if churn_ratio_bps >= 5_000
        || large_commits.len() >= 2
        || (!large_commits.is_empty() && churn_ratio_bps >= 3_000)
        || has_severe_hotspot
    {
        "high"
    } else if churn_ratio_bps >= 2_500
        || !large_commits.is_empty()
        || !cross_author_files.is_empty()
        || fixup_or_revert_commits >= 2
    {
        "medium"
    } else {
        "low"
    };

    Ok(TrajectoryReport {
        schema_version: GITOPS_SCHEMA_VERSION,
        max_commits: clamped,
        total_commits,
        fixup_or_revert_commits,
        churn_ratio_bps,
        hotspot_files,
        cross_author_files,
        large_commits,
        risk_level: risk_level.to_string(),
    })
}

/// Computes historical co-change coupling for `target_path` across up to
/// `max_commits.clamp(1, 200)` commits, returning up to `limit` companion paths
/// sorted descending by `together_count`.
pub fn compute_co_changes(
    repo_dir: &Path,
    target_path: &str,
    max_commits: usize,
    limit: usize,
) -> Result<Vec<CoChangeEntry>, String> {
    let clean_target = normalize_repo_rel_path(target_path)?;
    let clamped_commits = max_commits.clamp(1, 200);
    let clamped_limit = limit.clamp(1, 100);

    let commits = parse_git_numstat_log(repo_dir, clamped_commits)?;
    let mut target_commits = 0usize;
    let mut companion_counts: BTreeMap<String, usize> = BTreeMap::new();

    for c in &commits {
        if !c.file_stats.contains_key(&clean_target) {
            continue;
        }
        target_commits += 1;
        for other in c.file_stats.keys() {
            if other != &clean_target {
                *companion_counts.entry(other.clone()).or_insert(0) += 1;
            }
        }
    }

    if target_commits == 0 {
        return Ok(Vec::new());
    }

    let mut entries: Vec<CoChangeEntry> = companion_counts
        .into_iter()
        .map(|(path, together_count)| {
            let coupling_pct =
                (((together_count * 100) + (target_commits / 2)) / target_commits).min(100) as u32;
            CoChangeEntry {
                path,
                together_count,
                target_commits,
                coupling_pct,
            }
        })
        .collect();

    entries.sort_by(|a, b| {
        b.together_count
            .cmp(&a.together_count)
            .then_with(|| b.coupling_pct.cmp(&a.coupling_pct))
            .then_with(|| a.path.cmp(&b.path))
    });
    entries.truncate(clamped_limit);
    Ok(entries)
}

fn path_exists_at_commit(repo_dir: &Path, oid: &GitOid, rel_path: &str) -> bool {
    let Ok(clean_path) = normalize_repo_rel_path(rel_path) else {
        return false;
    };
    let spec = format!("{}:{clean_path}", oid.as_str());
    let args = vec![
        "-c".to_string(),
        "core.hooksPath=NUL".to_string(),
        "-c".to_string(),
        "submodule.recurse=false".to_string(),
        "cat-file".to_string(),
        "-e".to_string(),
        spec,
    ];
    run_sanitized_git(repo_dir, &args, 1024).is_ok_and(|out| out.exit_code == Some(0))
}

/// Evaluates PR readiness between `base_rev` and `head_rev` by combining AST function diffs,
/// high-complexity deltas (`complexity_after > 15` or `complexity_delta >= 5`), and missing
/// high-coupling co-change companions (`coupling_pct >= 60` with `together_count >= 2`).
pub fn build_pr_readiness(
    repo_dir: &Path,
    base_rev: &str,
    head_rev: &str,
) -> Result<PrReadinessReport, String> {
    let diff = func_diff::compare_repo_functions(repo_dir, base_rev, head_rev)?;
    let head_oid = GitOid::parse(&diff.head_oid)?;

    let touched_set: BTreeSet<String> = diff.changed_paths.iter().cloned().collect();

    let mut missing_by_companion: BTreeMap<String, MissingCompanion> = BTreeMap::new();
    for changed_path in diff.changed_paths.iter().take(MAX_PR_COCHANGE_SEEDS) {
        let co_changes = compute_co_changes(repo_dir, changed_path, 100, 25)?;
        for co in co_changes {
            if co.together_count < 2 || co.coupling_pct < 60 {
                continue;
            }
            if touched_set.contains(&co.path) {
                continue;
            }
            if !path_exists_at_commit(repo_dir, &head_oid, &co.path) {
                continue;
            }
            let candidate = MissingCompanion {
                changed_path: changed_path.clone(),
                companion_path: co.path.clone(),
                together_count: co.together_count,
                target_commits: co.target_commits,
                coupling_pct: co.coupling_pct,
            };
            match missing_by_companion.get(&co.path) {
                Some(existing)
                    if existing.coupling_pct > candidate.coupling_pct
                        || (existing.coupling_pct == candidate.coupling_pct
                            && existing.together_count >= candidate.together_count) => {}
                _ => {
                    missing_by_companion.insert(co.path, candidate);
                }
            }
        }
    }

    let mut missing_companions: Vec<MissingCompanion> =
        missing_by_companion.into_values().collect();
    missing_companions.sort_by(|a, b| {
        b.coupling_pct
            .cmp(&a.coupling_pct)
            .then_with(|| b.together_count.cmp(&a.together_count))
            .then_with(|| a.companion_path.cmp(&b.companion_path))
    });

    let mut high_complexity_functions = Vec::new();
    let mut findings = Vec::new();
    let mut has_critical = false;
    let mut has_warning = false;

    for entry in &diff.entries {
        let after_cc = entry.complexity_after.unwrap_or(0);
        if after_cc > 15 || entry.complexity_delta >= 5 {
            high_complexity_functions.push(entry.clone());
            let severe = after_cc > 25 || entry.complexity_delta >= 10;
            let severity = if severe {
                has_critical = true;
                "critical"
            } else {
                has_warning = true;
                "warning"
            };
            findings.push(PrReadinessFinding {
                severity: severity.to_string(),
                category: "high_complexity".to_string(),
                path: entry.path.clone(),
                symbol: Some(entry.name.clone()),
                message: format!(
                    "function '{}' has complexity_after={} (delta={:+})",
                    entry.name, after_cc, entry.complexity_delta
                ),
            });
        }

        if matches!(
            entry.change_kind,
            FunctionChangeKind::SignatureChanged | FunctionChangeKind::Removed
        ) && entry.visibility_before == Some(FunctionVisibility::Public)
        {
            findings.push(PrReadinessFinding {
                severity: "info".to_string(),
                category: "public_api_change".to_string(),
                path: entry.path.clone(),
                symbol: Some(entry.name.clone()),
                message: format!(
                    "public {} '{}' had {:?}",
                    entry.kind, entry.name, entry.change_kind
                ),
            });
        }
    }

    for mc in &missing_companions {
        has_warning = true;
        findings.push(PrReadinessFinding {
            severity: "warning".to_string(),
            category: "missing_co_change".to_string(),
            path: mc.companion_path.clone(),
            symbol: None,
            message: format!(
                "'{}' co-changed with '{}' in {}/{} commits ({}%), but was not updated in this diff",
                mc.companion_path,
                mc.changed_path,
                mc.together_count,
                mc.target_commits,
                mc.coupling_pct
            ),
        });
    }

    if !high_complexity_functions.is_empty() && !missing_companions.is_empty() {
        has_critical = true;
    }

    let verdict = if has_critical {
        "BLOCK_RELEASE"
    } else if has_warning {
        "NEEDS_REVIEW"
    } else {
        "PASS"
    };

    let summary_markdown = render_pr_summary_markdown(
        verdict,
        &diff,
        &findings,
        &missing_companions,
        &high_complexity_functions,
    );

    Ok(PrReadinessReport {
        schema_version: GITOPS_SCHEMA_VERSION,
        base_oid: diff.base_oid.clone(),
        head_oid: diff.head_oid.clone(),
        verdict: verdict.to_string(),
        summary_markdown,
        findings,
        missing_companions,
        high_complexity_functions,
        function_diff: diff,
    })
}

fn render_pr_summary_markdown(
    verdict: &str,
    diff: &FunctionDiffReport,
    findings: &[PrReadinessFinding],
    missing_companions: &[MissingCompanion],
    high_complexity: &[FunctionDiffEntry],
) -> String {
    let mut md = String::new();
    let _ = writeln!(md, "## PR Readiness: {verdict}");
    let _ = writeln!(
        md,
        "- **Range:** `{}` -> `{}` ({} changed paths)",
        &diff.base_oid[..8.min(diff.base_oid.len())],
        &diff.head_oid[..8.min(diff.head_oid.len())],
        diff.changed_paths.len()
    );
    let _ = writeln!(
        md,
        "- **Functions:** +{} added, -{} removed, ~{} body modified, {} signature changed, {} visibility changed, {} renamed/moved (net complexity {:+})",
        diff.summary.added,
        diff.summary.removed,
        diff.summary.body_modified,
        diff.summary.signature_changed,
        diff.summary.visibility_changed,
        diff.summary.renamed_or_moved,
        diff.summary.net_complexity_delta
    );
    let _ = writeln!(
        md,
        "- **Alerts:** {} high-complexity function(s), {} missing co-change companion(s), {} total finding(s)",
        high_complexity.len(),
        missing_companions.len(),
        findings.len()
    );
    for f in findings {
        let _ = writeln!(md, "  - [{}] `{}`: {}", f.severity, f.path, f.message);
    }
    md
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitops::clone::DisposableCloneDir;
    use std::fs;
    use std::process::{Command, Stdio};

    fn git_as(cwd: &Path, name: &str, email: &str, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "NUL")
            .env("GIT_AUTHOR_NAME", name)
            .env("GIT_AUTHOR_EMAIL", email)
            .env("GIT_COMMITTER_NAME", name)
            .env("GIT_COMMITTER_EMAIL", email)
            .output()
            .expect("run git in test");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn trajectory_co_changes_and_pr_readiness_end_to_end() {
        let temp = DisposableCloneDir::create(None).expect("temp dir");
        let repo = temp.path().join("repo");
        fs::create_dir_all(repo.join("src")).expect("mkdir src");

        git_as(
            &repo,
            "Alice",
            "alice@example.invalid",
            &["init", "--initial-branch=main"],
        );

        // Commit 1: initial coupled pair `src/service.rs` + `src/contract.rs` + `src/solo.rs`
        fs::write(
            repo.join("src/service.rs"),
            "pub fn process(x: i32) -> i32 {\n    x + 1\n}\n",
        )
        .unwrap();
        fs::write(
            repo.join("src/contract.rs"),
            "pub const VERSION: u32 = 1;\n",
        )
        .unwrap();
        fs::write(repo.join("src/solo.rs"), "pub fn ping() -> bool { true }\n").unwrap();
        git_as(&repo, "Alice", "alice@example.invalid", &["add", "."]);
        git_as(
            &repo,
            "Alice",
            "alice@example.invalid",
            &["commit", "-m", "feat: initial service and contract"],
        );

        // Commit 2 (Bob): co-change `src/service.rs` + `src/contract.rs` with fix subject
        fs::write(
            repo.join("src/service.rs"),
            "pub fn process(x: i32) -> i32 {\n    x + 2\n}\n",
        )
        .unwrap();
        fs::write(
            repo.join("src/contract.rs"),
            "pub const VERSION: u32 = 2;\n",
        )
        .unwrap();
        git_as(&repo, "Bob", "bob@example.invalid", &["add", "."]);
        git_as(
            &repo,
            "Bob",
            "bob@example.invalid",
            &["commit", "-m", "fix: align service and contract v2"],
        );

        // Commit 3 (Alice): co-change `src/service.rs` + `src/contract.rs` again
        fs::write(
            repo.join("src/service.rs"),
            "pub fn process(x: i32) -> i32 {\n    x + 3\n}\n",
        )
        .unwrap();
        fs::write(
            repo.join("src/contract.rs"),
            "pub const VERSION: u32 = 3;\n",
        )
        .unwrap();
        git_as(&repo, "Alice", "alice@example.invalid", &["add", "."]);
        git_as(
            &repo,
            "Alice",
            "alice@example.invalid",
            &["commit", "-m", "revert: restore contract v3 handling"],
        );
        let c3 = git_as(
            &repo,
            "Alice",
            "alice@example.invalid",
            &["rev-parse", "HEAD"],
        );

        // 1. Verify commit trajectory & hotspots & cross-author detection
        let traj = analyze_commit_trajectory(&repo, 50).expect("trajectory");
        assert_eq!(traj.total_commits, 3);
        assert_eq!(traj.fixup_or_revert_commits, 2);
        assert!(traj.churn_ratio_bps >= 6_000);
        assert_eq!(traj.risk_level, "high");
        assert_eq!(traj.hotspot_files[0].path, "src/service.rs");
        assert_eq!(traj.hotspot_files[0].commit_count, 3);
        assert_eq!(traj.hotspot_files[1].path, "src/contract.rs");
        assert_eq!(traj.hotspot_files[1].commit_count, 3);
        assert!(traj.hotspot_files[0].lines_churned > traj.hotspot_files[1].lines_churned);
        assert!(
            traj.cross_author_files
                .iter()
                .any(|f| f.path == "src/service.rs" && f.author_count == 2)
        );

        // 2. Verify co-change coupling
        let co = compute_co_changes(&repo, "src/service.rs", 50, 10).expect("co_changes");
        assert!(!co.is_empty());
        assert_eq!(co[0].path, "src/contract.rs");
        assert_eq!(co[0].together_count, 3);
        assert_eq!(co[0].target_commits, 3);
        assert_eq!(co[0].coupling_pct, 100);

        // 3. Commit 4: clean small change to `src/solo.rs` -> PR readiness PASS
        fs::write(
            repo.join("src/solo.rs"),
            "pub fn ping() -> bool { true }\npub fn pong() -> bool { false }\n",
        )
        .unwrap();
        git_as(&repo, "Alice", "alice@example.invalid", &["add", "."]);
        git_as(
            &repo,
            "Alice",
            "alice@example.invalid",
            &["commit", "-m", "feat: add pong helper"],
        );
        let c4 = git_as(
            &repo,
            "Alice",
            "alice@example.invalid",
            &["rev-parse", "HEAD"],
        );

        let pass_pr = build_pr_readiness(&repo, &c3, &c4).expect("pass pr");
        assert_eq!(pass_pr.verdict, "PASS");
        assert!(pass_pr.missing_companions.is_empty());

        // 4. Commit 5: modify `src/service.rs` WITHOUT `src/contract.rs` -> NEEDS_REVIEW
        fs::write(
            repo.join("src/service.rs"),
            "pub fn process(x: i32) -> i32 {\n    x + 4\n}\n",
        )
        .unwrap();
        git_as(&repo, "Alice", "alice@example.invalid", &["add", "."]);
        git_as(
            &repo,
            "Alice",
            "alice@example.invalid",
            &["commit", "-m", "feat: bump process offset"],
        );
        let c5 = git_as(
            &repo,
            "Alice",
            "alice@example.invalid",
            &["rev-parse", "HEAD"],
        );

        let review_pr = build_pr_readiness(&repo, &c4, &c5).expect("needs_review pr");
        assert_eq!(review_pr.verdict, "NEEDS_REVIEW");
        assert_eq!(review_pr.missing_companions.len(), 1);
        assert_eq!(
            review_pr.missing_companions[0].companion_path,
            "src/contract.rs"
        );

        // 5. Commit 6: modify `src/service.rs` WITHOUT `src/contract.rs` AND spike complexity -> BLOCK_RELEASE
        fs::write(
            repo.join("src/service.rs"),
            r#"
pub fn process(x: i32) -> i32 {
    if x == 1 || x == 2 || x == 3 {
        for i in 0..x {
            if i % 2 == 0 && i > 4 {
                return i;
            }
        }
    }
    x + 5
}
"#,
        )
        .unwrap();
        git_as(&repo, "Alice", "alice@example.invalid", &["add", "."]);
        git_as(
            &repo,
            "Alice",
            "alice@example.invalid",
            &["commit", "-m", "feat: complex branchy logic"],
        );
        let c6 = git_as(
            &repo,
            "Alice",
            "alice@example.invalid",
            &["rev-parse", "HEAD"],
        );

        let block_pr = build_pr_readiness(&repo, &c5, &c6).expect("block_release pr");
        assert_eq!(block_pr.verdict, "BLOCK_RELEASE");
        assert!(!block_pr.high_complexity_functions.is_empty());
        assert!(!block_pr.missing_companions.is_empty());
        assert!(block_pr.summary_markdown.contains("BLOCK_RELEASE"));
    }
}
