use crate::{platform_ipc::blocking, qa_progress::QaRequests, studio};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use ui_automation::agent::{skills, specialists};
use ui_automation::defects::{
    self, DefectFilter, DefectRecord, DefectSeverity, DefectStatus, NewDefectInput,
};
use ui_automation::gitops::{func_diff, trajectory};
use ui_automation::{qe, repo_library, sec_api, workspace};

pub(crate) fn resolve_repo_target(target: &str) -> Result<PathBuf, String> {
    if target != "workspace" {
        return Err("Unknown Studio repository target".into());
    }
    let (_, candidate) = workspace::resolve_builtin(&studio::repo_root()?, target)?;
    require_git_directory(candidate)
}

fn resolve_gitops_target(target: &str) -> Result<PathBuf, String> {
    if target.starts_with("folder-") {
        return require_git_directory(workspace::resolve_registered(target)?);
    }
    resolve_repo_target(target)
}

fn require_git_directory(candidate: PathBuf) -> Result<PathBuf, String> {
    if !workspace::has_git_directory(&candidate) {
        return Err("Git operations require a folder with a local .git directory".into());
    }
    Ok(candidate)
}

#[tauri::command]
pub(crate) async fn ipc_sync_knowledge_graph(
    workspace: String,
) -> Result<ui_automation::source_graph::knowledge::SyncReport, String> {
    blocking(move || ui_automation::source_graph::knowledge::sync_catalog(&workspace)).await
}

pub(crate) fn resolve_quality_target(target: &str) -> Result<PathBuf, String> {
    match target {
        "web-fixture" | "tauri-fixture" => studio::resolve_approved_target_dir(target),
        target if target.starts_with("folder-") => workspace::resolve_registered(target),
        _ => resolve_repo_target(target),
    }
}

#[tauri::command]
pub(crate) async fn ipc_gitops_func_diff(
    repo_target: String,
    base_rev: String,
    head_rev: String,
    run_id: Option<u32>,
    requests: tauri::State<'_, QaRequests>,
) -> Result<Value, String> {
    let progress = requests.get(run_id)?;
    blocking(move || {
        progress.phase("Comparing Git revisions and functions")?;
        let repo = resolve_gitops_target(&repo_target)?;
        let selected = repo_target.starts_with("folder-");
        let (diff, pr_verdict, pr_summary_markdown, missing_companions) = if selected {
            let diff = func_diff::compare_repo_functions(&repo, &base_rev, &head_rev)?;
            (diff, "review_required".into(), "Changed functions are available for review. Business coverage requires approved cases.".into(), Vec::new())
        } else {
            let readiness = trajectory::build_pr_readiness(&repo, &base_rev, &head_rev)?;
            (readiness.function_diff, readiness.verdict, readiness.summary_markdown, readiness.missing_companions)
        };
        let impact = if repo_target.starts_with("folder-") {
            json!({
                "impacted_files": &diff.changed_paths,
                "impacted_symbols": [],
                "impacted_controls": [],
                "recommended_checks": [],
                "rationale": ["This workspace has no configured business test profiles."],
            })
        } else {
            let plan = func_diff::plan_impacted_qa(&repo, &diff)?;
            let rationale: Vec<_> = plan.source_graph_note.into_iter()
                .chain(plan.check_recommendations.into_iter().map(|check| {
                    format!("{} · {}", check.check_id, check.reason)
                }))
                .collect();
            json!({
                "impacted_files": plan.impacted_files.into_iter().map(|file| file.rel_path).collect::<Vec<_>>(),
                "impacted_symbols": plan.impacted_symbols.into_iter().map(|symbol| symbol.name).collect::<Vec<_>>(),
                "impacted_controls": plan.impacted_controls.into_iter().map(|control| control.test_id).collect::<Vec<_>>(),
                "recommended_checks": plan.recommended_checks,
                "rationale": rationale,
            })
        };
        let skipped_paths: BTreeSet<_> = diff
            .skipped_files
            .iter()
            .filter_map(|entry| {
                let (path, reason) = entry.split_once(": ")?;
                if reason == "unsupported extension" {
                    return Some(path);
                }
                path.rsplit_once('@').map(|(path, _)| path)
            })
            .collect();
        let files_inspected = diff
            .changed_paths
            .iter()
            .filter(|path| !skipped_paths.contains(path.as_str()))
            .count();
        progress.phase("Analyzing pinned source and business impact")?;
        let (blast_radius, blast_error) = match ui_automation::blast_radius::analyze(&repo, &diff) {
            Ok(report) => (Some(report), None),
            Err(error) => (None, Some(error)),
        };
        progress.phase("Reading commit history and authors")?;
        let (commits, history_error) = match trajectory::commits_in_comparison(&repo, &diff.base_oid, &diff.head_oid) {
            Ok(commits) => (commits, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        progress.phase("Preparing the unified diff")?;
        let (patch, patch_truncated, patch_error) = match trajectory::patch_in_comparison(&repo, &diff.base_oid, &diff.head_oid) {
            Ok((patch, truncated)) => (patch, truncated, None),
            Err(error) => (String::new(), false, Some(error)),
        };
        progress.check()?;
        let functions: Vec<_> = diff
            .entries
            .iter()
            .map(|entry| {
                json!({
                    "rel_path": entry.path,
                    "name": entry.name,
                    "kind": entry.kind,
                    "change_kind": entry.change_kind,
                    "signature_before": entry.signature_before,
                    "signature_after": entry.signature_after,
                    "visibility_before": entry.visibility_before,
                    "visibility_after": entry.visibility_after,
                    "lines_delta": entry.lines_delta,
                    "complexity_before": entry.complexity_before,
                    "complexity_after": entry.complexity_after,
                    "complexity_delta": entry.complexity_delta,
                    "renamed_from": entry.previous_name.as_ref().or(entry.previous_path.as_ref()),
                })
            })
            .collect();
        let companions: Vec<_> = missing_companions
            .into_iter()
            .map(|item| {
                json!({
                    "path": item.companion_path,
                    "coupling_pct": item.coupling_pct,
                    "together_count": item.together_count,
                })
            })
            .collect();
        Ok(json!({
            "diff": {
                "base_rev": diff.base_rev,
                "head_rev": diff.head_rev,
                "base_oid": diff.base_oid,
                "head_oid": diff.head_oid,
                "files_inspected": files_inspected,
                "truncated": diff.truncated,
                "changed_paths": diff.changed_paths,
                "buttons": diff.buttons,
                "functions": functions,
                "added_count": diff.summary.added,
                "removed_count": diff.summary.removed,
                "signature_changed_count": diff.summary.signature_changed,
                "body_modified_count": diff.summary.body_modified,
                "renamed_count": diff.summary.renamed_or_moved,
                "skipped_files": diff.skipped_files,
            },
            "impact": impact,
            "blast_radius": blast_radius,
            "blast_error": blast_error,
            "pr_verdict": pr_verdict,
            "pr_summary_markdown": pr_summary_markdown,
            "missing_companions": companions,
            "commits": commits,
            "history_error": history_error,
            "patch": patch,
            "patch_truncated": patch_truncated,
            "patch_error": patch_error,
        }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_gitops_commit_graph(
    repo_target: String,
    max_commits: Option<usize>,
) -> Result<Value, String> {
    blocking(move || {
        let repo = resolve_gitops_target(&repo_target)?;
        let nodes = trajectory::commit_graph(&repo, max_commits.unwrap_or(60))?;
        Ok(json!({ "nodes": nodes }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_gitops_commit_patch(
    repo_target: String,
    oid: String,
) -> Result<Value, String> {
    blocking(move || {
        let repo = resolve_gitops_target(&repo_target)?;
        let (patch, truncated) = trajectory::commit_patch(&repo, &oid)?;
        Ok(json!({
            "oid": oid,
            "patch": patch,
            "truncated": truncated,
        }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_gitops_trajectory(
    repo_target: String,
    max_commits: usize,
) -> Result<Value, String> {
    blocking(move || {
        let repo = resolve_gitops_target(&repo_target)?;
        let report = trajectory::analyze_commit_trajectory(&repo, max_commits)?;
        let hotspots: Vec<_> = report
            .hotspot_files
            .into_iter()
            .map(|item| {
                json!({
                    "path": item.path,
                    "commits": item.commit_count,
                    "lines_churned": item.lines_churned,
                })
            })
            .collect();
        let large_commits: Vec<_> = report
            .large_commits
            .into_iter()
            .map(|item| {
                json!({
                    "oid": item.oid,
                    "subject": item.subject,
                    "lines": item.lines_churned,
                    "files": item.files_changed,
                })
            })
            .collect();
        Ok(json!({
            "total_commits": report.total_commits,
            "fixup_or_revert_commits": report.fixup_or_revert_commits,
            "churn_ratio_bps": report.churn_ratio_bps,
            "risk_level": report.risk_level,
            "hotspot_files": hotspots,
            "cross_author_files": report.cross_author_files.into_iter().map(|file| file.path).collect::<Vec<_>>(),
            "large_commits": large_commits,
        }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_defects_list() -> Result<Vec<DefectRecord>, String> {
    blocking(|| defects::list_defects(&DefectFilter::default())).await
}

#[tauri::command]
pub(crate) async fn ipc_defect_record(
    title: String,
    severity: DefectSeverity,
    agent_source: String,
    expected: String,
    actual: String,
    code_suggestion: String,
    file_ref: Option<String>,
) -> Result<DefectRecord, String> {
    if expected.trim().is_empty() || actual.trim().is_empty() {
        return Err("Expected and observed behavior are required".into());
    }
    blocking(move || {
        defects::record_or_dedup_defect(NewDefectInput {
            app_name: "QA Forge".into(),
            branch: "working-tree".into(),
            commit_sha: String::new(),
            tested_date: String::new(),
            tested_by: "Studio operator".into(),
            assigned_to: String::new(),
            agent_source,
            severity,
            title,
            expected,
            actual,
            repro_steps: Vec::new(),
            code_suggestion,
            file_ref,
            evidence_paths: Vec::new(),
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_defect_update_status(
    id: String,
    status: DefectStatus,
) -> Result<DefectRecord, String> {
    if status == DefectStatus::Notified {
        return Err("Record notification through the confirmed connector workflow".into());
    }
    blocking(move || defects::update_defect_status(&id, status, None, None)).await
}

#[tauri::command]
pub(crate) async fn ipc_defects_export(
    severity: Option<DefectSeverity>,
    status: Option<DefectStatus>,
) -> Result<Value, String> {
    blocking(move || {
        let export = defects::build_bug_sheet(&DefectFilter {
            severity,
            status,
            ..DefectFilter::default()
        })?;
        Ok(json!({
            "markdown": export.markdown,
            "csv": export.csv,
            "html": export.html,
            "saved_html_path": export.html_path,
            "saved_md_path": export.markdown_path,
            "saved_csv_path": export.csv_path,
        }))
    })
    .await
}

fn audit_lockfiles(root: &Path, target: &str) -> Result<(usize, BTreeSet<String>, bool), String> {
    let lock_roots: &[(&str, &str)] = match target {
        "workspace" => &[
            ("", "Cargo.lock"),
            ("studio", "package-lock.json"),
            ("studio/src-tauri", "Cargo.lock"),
        ],
        "tauri-fixture" => &[("src-tauri", "Cargo.lock")],
        target if target.starts_with("folder-") => &[("", "")],
        _ => &[("", "package-lock.json")],
    };
    let mut count = 0;
    let mut forbidden = BTreeSet::new();
    let mut passed = true;
    let directories: Vec<_> = if target.starts_with("folder-") {
        workspace::package_directories(root)?
            .into_iter()
            .map(|dir| (dir, ""))
            .collect()
    } else {
        lock_roots
            .iter()
            .map(|(rel, required)| {
                (
                    if rel.is_empty() {
                        root.to_path_buf()
                    } else {
                        root.join(rel)
                    },
                    *required,
                )
            })
            .collect()
    };
    for (dir, required) in directories {
        if fs::canonicalize(&dir).ok().as_ref() != Some(&dir) {
            return Err("Studio lockfile audit directory is unavailable or redirected".into());
        }
        for filename in ["Cargo.lock", "package-lock.json"] {
            let path = dir.join(filename);
            match fs::symlink_metadata(&path) {
                Ok(metadata)
                    if metadata.is_file()
                        && fs::canonicalize(&path).ok().as_ref() == Some(&path) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(format!("Invalid audit input '{filename}'")),
            }
        }
        let report = sec_api::audit_repo_lockfiles(&dir)?;
        count += report.lockfiles_found.len();
        passed &= if required.is_empty() {
            report.lockfiles_found.is_empty() || report.passed
        } else {
            report.passed && report.lockfiles_found.iter().any(|name| name == required)
        };
        forbidden.extend(report.findings.into_iter().filter_map(|finding| {
            (finding.kind == "forbidden_dependency").then_some(finding.package)
        }));
    }
    Ok((count, forbidden, passed && count > 0))
}

#[tauri::command]
pub(crate) async fn ipc_code_quality_overview(
    state: tauri::State<'_, crate::studio::StudioState>,
    target: String,
    use_llm: Option<bool>,
    run_id: Option<u32>,
    requests: tauri::State<'_, QaRequests>,
) -> Result<Value, String> {
    let progress = requests.get(run_id)?;
    let client_opt = if use_llm.unwrap_or(false) {
        let settings = state
            .provider_settings
            .lock()
            .map_err(|_| "provider settings lock poisoned".to_string())?
            .clone();
        if !settings.provider.is_local() && !settings.allow_cloud {
            return Err("Cloud AI egress is disabled in Studio settings.".to_string());
        }
        Some(ui_automation::agent::provider::MultiProviderClient::new(
            crate::studio::build_provider_config(&settings)?,
        ))
    } else {
        None
    };
    blocking(move || {
        progress.phase("Opening the selected source folder")?;
        let repo = resolve_quality_target(&target)?;
        let (quality, architecture) =
            qe::boundaries::inspect_source_tree_with_llm(&repo, client_opt.as_ref(), &progress)?;
        progress.phase("Auditing dependency lockfiles")?;
        let (lockfiles, forbidden, lockfiles_passed) = audit_lockfiles(&repo, &target)?;
        progress.check()?;
        let gate_passed = !target.starts_with("folder-")
            && quality.files_scanned > 0
            && quality.parse_error_files.is_empty()
            && quality.skipped_files.is_empty()
            && !quality.truncated
            && architecture.skipped_files.is_empty()
            && !architecture.truncated
            && architecture.passed
            && lockfiles_passed;
        let violations: Vec<_> = architecture
            .violations
            .into_iter()
            .map(|item| {
                json!({
                    "rule": item.rule_id,
                    "from_path": item.path,
                    "target": item.forbidden_target,
                    "detail": item.detail,
                })
            })
            .collect();
        let duplicates: Vec<_> = quality
            .duplicate_body_groups
            .into_iter()
            .map(|group| {
                json!({
                    "fingerprint": group.body_fingerprint,
                    "occurrences": group.locations,
                })
            })
            .collect();
        Ok(json!({
            "gate_passed": gate_passed,
            "files_scanned": quality.files_scanned,
            "total_functions": quality.total_functions,
            "parse_error_files": quality.parse_error_files.len(),
            "parse_error_paths": quality.parse_error_files,
            "skipped_files": quality.skipped_files.len(),
            "truncated": quality.truncated || architecture.truncated,
            "high_complexity": quality.high_complexity_functions,
            "review": quality.review,
            "duplicate_groups": duplicates,
            "boundary_violations": violations,
            "cycles": architecture.cycles.into_iter().map(|cycle| cycle.files).collect::<Vec<_>>(),
            "forbidden_deps_found": forbidden,
            "lockfiles_verified": lockfiles,
            "lockfile_audit_passed": lockfiles_passed,
        }))
    })
    .await
}

fn snapshot_payload(meta: repo_library::RepoLibrarySnapshotMeta) -> Value {
    json!({
        "snapshot_id": meta.snapshot_id,
        "repo_id": meta.repo_id,
        "branch": meta.branch,
        "commit_oid": meta.commit_oid,
        "files_count": meta.files_indexed,
        "docs_count": meta.docs_count,
        "symbols_count": meta.symbols_count,
        "commits_count": meta.commits_count,
        "created_ms": meta.created_at_epoch_ms,
    })
}

#[tauri::command]
pub(crate) async fn ipc_repo_lib_list() -> Result<Vec<Value>, String> {
    blocking(|| {
        Ok(repo_library::list_snapshots()?
            .into_iter()
            .map(snapshot_payload)
            .collect())
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_repo_lib_branches(repo_target: String) -> Result<Vec<String>, String> {
    blocking(move || repo_library::list_repo_branches(&resolve_gitops_target(&repo_target)?)).await
}

#[tauri::command]
pub(crate) async fn ipc_repo_lib_scan(
    repo_target: String,
    branch: String,
) -> Result<Value, String> {
    blocking(move || {
        let repo = resolve_gitops_target(&repo_target)?;
        let snapshot = repo_library::scan_branch_snapshot(&repo, &repo_target, &branch)?;
        Ok(snapshot_payload(snapshot.meta))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_repo_lib_query(
    snapshot_id: String,
    question: String,
) -> Result<repo_library::RepoLibraryAnswer, String> {
    blocking(move || repo_library::query_snapshot(&snapshot_id, &question, 12)).await
}

#[tauri::command]
pub(crate) async fn ipc_repo_lib_delta(
    repo_target: String,
    from_branch: String,
    to_branch: String,
) -> Result<Value, String> {
    blocking(move || {
        let repo = resolve_gitops_target(&repo_target)?;
        let delta = repo_library::compare_branches(&repo, &from_branch, &to_branch)?;
        let symbol_deltas: Vec<_> = delta
            .symbol_deltas
            .into_iter()
            .map(|item| {
                format!(
                    "{}: {} {} ({})",
                    item.change, item.kind, item.name, item.path
                )
            })
            .collect();
        Ok(json!({
            "from_branch": delta.from_branch,
            "to_branch": delta.to_branch,
            "added_files": delta.added_files,
            "modified_files": delta.modified_files,
            "deleted_files": delta.deleted_files,
            "markdown_docs_changed": delta.markdown_docs_changed,
            "symbol_deltas": symbol_deltas,
        }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_repo_lib_export_bundle(snapshot_id: String) -> Result<String, String> {
    blocking(move || {
        repo_library::export_markdown_bundle(&snapshot_id, repo_library::DEFAULT_EXPORT_MAX_BYTES)
    })
    .await
}

#[tauri::command]
pub(crate) fn ipc_specialists_list() -> Result<Vec<specialists::SpecialistSpec>, String> {
    specialists::list_specialists()
}

#[tauri::command]
pub(crate) fn ipc_skills_list() -> Result<Vec<skills::SkillSummary>, String> {
    skills::list_skills(None)
}

#[tauri::command]
pub(crate) fn ipc_skill_get(name: String) -> Result<skills::SkillDocument, String> {
    skills::get_skill(&name)?.ok_or_else(|| "Skill was not found".into())
}

#[tauri::command]
pub(crate) fn ipc_skill_save(
    name: String,
    category: String,
    description: String,
    body: String,
) -> Result<skills::SkillDocument, String> {
    skills::save_custom_skill(&name, &category, &description, &body)
}
