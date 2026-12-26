use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use tree_sitter::{Language as TsLanguage, Node, Parser};

pub const MAX_SNAPSHOT_FILES: usize = 1_000;
pub const MAX_BLOB_BYTES: usize = 256 * 1024;
pub const MAX_RECENT_COMMITS: usize = 30;
pub const MAX_QUERY_LIMIT: usize = 50;
pub const DEFAULT_EXPORT_MAX_BYTES: usize = 512 * 1024;
pub const MAX_EXPORT_BYTES_CAP: usize = 4 * 1024 * 1024;

const MAX_AST_DEPTH: usize = 128;
const MAX_AST_NODES: usize = 60_000;
const MAX_COMPARE_SYMBOL_FILES: usize = 60;
const GIT_CMD_TIMEOUT_SECS: u64 = 15;
const GIT_MAX_LIST_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoLibrarySnapshotMeta {
    pub snapshot_id: String,
    pub repo_id: String,
    pub branch: String,
    pub commit_oid: String,
    pub created_at_epoch_ms: u64,
    pub files_indexed: usize,
    pub docs_count: usize,
    pub symbols_count: usize,
    pub features_count: usize,
    pub commits_count: usize,
    pub db_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocSection {
    pub path: String,
    pub heading: String,
    pub level: usize,
    pub line_number: usize,
    pub excerpt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibrarySymbol {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryFeature {
    pub path: String,
    pub feature_kind: String,
    pub name: String,
    pub line_number: usize,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitSummary {
    pub oid: String,
    pub short_oid: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoLibrarySnapshot {
    pub meta: RepoLibrarySnapshotMeta,
    pub skipped_files: usize,
    pub truncated_tree: bool,
    pub docs: Vec<DocSection>,
    pub symbols: Vec<LibrarySymbol>,
    pub features: Vec<LibraryFeature>,
    pub recent_commits: Vec<CommitSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryCitation {
    pub kind: String,
    pub path: String,
    pub title: String,
    pub snippet: String,
    pub line_hint: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoLibraryAnswer {
    pub snapshot_id: String,
    pub question: String,
    pub normalized_terms: Vec<String>,
    pub summary: String,
    pub citations: Vec<LibraryCitation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolDelta {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub change: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchDeltaReport {
    pub from_branch: String,
    pub to_branch: String,
    pub from_oid: String,
    pub to_oid: String,
    pub added_files: Vec<String>,
    pub modified_files: Vec<String>,
    pub deleted_files: Vec<String>,
    pub markdown_docs_changed: Vec<String>,
    pub symbol_deltas: Vec<SymbolDelta>,
}

/// Lists known local and remote-tracking branches and tags without fetching.
pub fn list_repo_branches(repo_dir: &Path) -> Result<Vec<String>, String> {
    validate_repo_dir(repo_dir)?;
    let out = run_git_readonly(
        repo_dir,
        &[
            "for-each-ref",
            "--format=%(refname:short)%09%(symref)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
        GIT_MAX_LIST_BYTES,
    )?;
    let text = String::from_utf8_lossy(&out);
    let mut refs: Vec<String> = Vec::new();
    let mut seen = BTreeSet::new();
    for line in text.lines() {
        let (reference, symbolic) = line.split_once('\t').unwrap_or((line, ""));
        if !symbolic.trim().is_empty() {
            continue;
        }
        let r = reference.trim();
        if !r.is_empty() && seen.insert(r.to_string()) {
            refs.push(r.to_string());
        }
    }
    Ok(refs)
}

/// Captures a read-only multi-branch repository snapshot without ever running `git checkout`,
/// persisting FTS5-indexed docs, symbols, features, files, and commits into `.qa-data/repo-library/`.
pub fn scan_branch_snapshot(
    repo_dir: &Path,
    repo_id: &str,
    branch: &str,
) -> Result<RepoLibrarySnapshot, String> {
    validate_repo_dir(repo_dir)?;
    validate_repo_id(repo_id)?;
    validate_git_ref(branch)?;

    let commit_oid = resolve_commit_oid(repo_dir, branch)?;
    let (tree_paths, truncated_tree) = list_tree_paths(repo_dir, &commit_oid)?;

    let mut docs: Vec<DocSection> = Vec::new();
    let mut symbols: Vec<LibrarySymbol> = Vec::new();
    let mut features: Vec<LibraryFeature> = Vec::new();
    let mut indexed_files: Vec<(String, usize, String)> = Vec::new();
    let mut skipped_files = 0usize;

    for rel_path in &tree_paths {
        if is_binary_or_ignored_path(rel_path) {
            skipped_files += 1;
            continue;
        }
        let Some(raw_bytes) = read_git_blob_bounded(repo_dir, &commit_oid, rel_path)? else {
            skipped_files += 1;
            continue;
        };
        let Ok(raw_text) = String::from_utf8(raw_bytes) else {
            skipped_files += 1;
            continue;
        };

        let scrubbed = scrub_secrets_in_text(&raw_text);
        let byte_len = scrubbed.len();

        if is_markdown_path(rel_path) {
            let file_docs = extract_markdown_sections(rel_path, &scrubbed);
            docs.extend(file_docs);
        }

        if let Some(ts_lang) = ts_language_for_path(rel_path) {
            let file_syms = extract_symbols_for_source(rel_path, &scrubbed, &ts_lang);
            symbols.extend(file_syms);
        }

        let file_feats = extract_features_from_text(rel_path, &scrubbed);
        features.extend(file_feats);

        let preview: String = scrubbed
            .lines()
            .filter(|l| !l.trim().is_empty())
            .take(12)
            .collect::<Vec<_>>()
            .join("\n");
        indexed_files.push((rel_path.clone(), byte_len, truncate_chars(&preview, 600)));
    }

    let recent_commits = read_recent_commits(repo_dir, &commit_oid, MAX_RECENT_COMMITS)?;
    let created_at_epoch_ms = crate::runtime::epoch_ms_now();
    let snapshot_id = build_snapshot_id(repo_id, branch, &commit_oid);
    validate_snapshot_id(&snapshot_id)?;

    let lib_dir = ensure_library_dir()?;
    let db_path = lib_dir.join(format!("{snapshot_id}.sqlite"));
    if db_path.exists() {
        let _ = fs::remove_file(&db_path);
    }

    let meta = RepoLibrarySnapshotMeta {
        snapshot_id: snapshot_id.clone(),
        repo_id: repo_id.to_string(),
        branch: branch.to_string(),
        commit_oid,
        created_at_epoch_ms,
        files_indexed: indexed_files.len(),
        docs_count: docs.len(),
        symbols_count: symbols.len(),
        features_count: features.len(),
        commits_count: recent_commits.len(),
        db_path: db_path.display().to_string(),
    };

    persist_snapshot_sqlite(
        &db_path,
        &meta,
        &indexed_files,
        &docs,
        &symbols,
        &features,
        &recent_commits,
    )?;

    Ok(RepoLibrarySnapshot {
        meta,
        skipped_files,
        truncated_tree,
        docs,
        symbols,
        features,
        recent_commits,
    })
}

/// Lists all persisted snapshots in `.qa-data/repo-library/`, ordered newest first.
pub fn list_snapshots() -> Result<Vec<RepoLibrarySnapshotMeta>, String> {
    let dir = crate::runtime::resolve_qa_data_subdir("repo-library")?;
    if !dir.exists() {
        return Ok(Vec::new());
    }

    let mut metas = Vec::new();
    let entries = fs::read_dir(&dir).map_err(|err| {
        format!(
            "failed reading repo-library directory '{}': {err}",
            dir.display()
        )
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("sqlite") {
            continue;
        }
        if let Ok(meta) = read_snapshot_meta_from_db(&path) {
            metas.push(meta);
        }
    }

    metas.sort_by(|a, b| {
        b.created_at_epoch_ms
            .cmp(&a.created_at_epoch_ms)
            .then_with(|| a.snapshot_id.cmp(&b.snapshot_id))
    });
    Ok(metas)
}

/// Queries a persisted snapshot using SQLite FTS5 and returns a grounded summary + citations.
pub fn query_snapshot(
    snapshot_id: &str,
    question: &str,
    limit: usize,
) -> Result<RepoLibraryAnswer, String> {
    validate_snapshot_id(snapshot_id)?;
    let clamped_limit = limit.clamp(1, MAX_QUERY_LIMIT);
    let db_path = resolve_snapshot_db_path(snapshot_id)?;
    let conn = open_readonly_db(&db_path)?;
    let meta = load_meta_from_conn(&conn, &db_path)?;

    let terms = tokenize_question_terms(question);
    let mut citations = Vec::new();

    if !terms.is_empty() {
        let fts_expr = terms
            .iter()
            .map(|t| format!("\"{t}\"*"))
            .collect::<Vec<_>>()
            .join(" OR ");

        let mut stmt = conn
            .prepare(
                "SELECT e.kind, e.path, e.title, e.body, e.line_hint
                 FROM library_fts
                 JOIN library_entries e ON e.id = library_fts.rowid
                 WHERE library_fts MATCH ?1
                 ORDER BY bm25(library_fts)
                 LIMIT ?2",
            )
            .map_err(|err| format!("preparing FTS5 query failed: {err}"))?;

        let rows = stmt
            .query_map(params![fts_expr, clamped_limit as i64], |row| {
                let kind: String = row.get(0)?;
                let path: String = row.get(1)?;
                let title: String = row.get(2)?;
                let body: String = row.get(3)?;
                let line_opt: Option<i64> = row.get(4)?;
                Ok(LibraryCitation {
                    kind,
                    path,
                    title,
                    snippet: truncate_chars(&body, 240),
                    line_hint: line_opt.and_then(|n| usize::try_from(n).ok()),
                })
            })
            .map_err(|err| format!("executing FTS5 query failed: {err}"))?;

        for r in rows {
            citations.push(r.map_err(|e| format!("reading FTS5 row failed: {e}"))?);
        }
    }

    if citations.is_empty() {
        let mut fallback = conn
            .prepare(
                "SELECT kind, path, title, body, line_hint
                 FROM library_entries
                 ORDER BY id ASC
                 LIMIT ?1",
            )
            .map_err(|err| format!("preparing fallback query failed: {err}"))?;
        let rows = fallback
            .query_map(params![clamped_limit.min(5) as i64], |row| {
                let line_opt: Option<i64> = row.get(4)?;
                Ok(LibraryCitation {
                    kind: row.get(0)?,
                    path: row.get(1)?,
                    title: row.get(2)?,
                    snippet: truncate_chars(&row.get::<_, String>(3)?, 240),
                    line_hint: line_opt.and_then(|n| usize::try_from(n).ok()),
                })
            })
            .map_err(|err| format!("executing fallback query failed: {err}"))?;
        for r in rows {
            citations.push(r.map_err(|e| format!("reading fallback row failed: {e}"))?);
        }
    }

    let summary = synthesize_grounded_summary(&meta, question, &terms, &citations);
    Ok(RepoLibraryAnswer {
        snapshot_id: snapshot_id.to_string(),
        question: question.to_string(),
        normalized_terms: terms,
        summary,
        citations,
    })
}

/// Compares two branches or tags without checking out either ref, computing file, doc, and symbol deltas.
pub fn compare_branches(
    repo_dir: &Path,
    from_branch: &str,
    to_branch: &str,
) -> Result<BranchDeltaReport, String> {
    validate_repo_dir(repo_dir)?;
    validate_git_ref(from_branch)?;
    validate_git_ref(to_branch)?;

    let from_oid = resolve_commit_oid(repo_dir, from_branch)?;
    let to_oid = resolve_commit_oid(repo_dir, to_branch)?;

    let diff_bytes = run_git_readonly(
        repo_dir,
        &["diff", "--name-status", "--no-renames", &from_oid, &to_oid],
        GIT_MAX_LIST_BYTES,
    )?;
    let diff_text = String::from_utf8_lossy(&diff_bytes);

    let mut added_files = Vec::new();
    let mut modified_files = Vec::new();
    let mut deleted_files = Vec::new();
    let mut markdown_docs_changed = Vec::new();
    let mut code_changes: Vec<(&str, String)> = Vec::new();

    for line in diff_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, '\t');
        let status = parts.next().unwrap_or("").trim();
        let Some(raw_path) = parts.next().map(str::trim).filter(|p| !p.is_empty()) else {
            continue;
        };
        let path = raw_path.to_string();
        if is_markdown_path(&path) {
            markdown_docs_changed.push(path.clone());
        }
        match status.chars().next().unwrap_or('M') {
            'A' => {
                code_changes.push(("A", path.clone()));
                added_files.push(path);
            }
            'D' => {
                code_changes.push(("D", path.clone()));
                deleted_files.push(path);
            }
            _ => {
                code_changes.push(("M", path.clone()));
                modified_files.push(path);
            }
        }
    }

    let mut symbol_deltas = Vec::new();
    for (status, path) in code_changes.into_iter().take(MAX_COMPARE_SYMBOL_FILES) {
        let Some(ts_lang) = ts_language_for_path(&path) else {
            continue;
        };
        let before_syms = if status == "A" {
            BTreeMap::new()
        } else {
            read_symbols_at_oid(repo_dir, &from_oid, &path, &ts_lang)?
        };
        let after_syms = if status == "D" {
            BTreeMap::new()
        } else {
            read_symbols_at_oid(repo_dir, &to_oid, &path, &ts_lang)?
        };

        for (sym_name, sym_kind) in &after_syms {
            if !before_syms.contains_key(sym_name) {
                symbol_deltas.push(SymbolDelta {
                    path: path.clone(),
                    name: sym_name.clone(),
                    kind: sym_kind.clone(),
                    change: "added".to_string(),
                });
            }
        }
        for (sym_name, sym_kind) in &before_syms {
            if !after_syms.contains_key(sym_name) {
                symbol_deltas.push(SymbolDelta {
                    path: path.clone(),
                    name: sym_name.clone(),
                    kind: sym_kind.clone(),
                    change: "removed".to_string(),
                });
            }
        }
    }

    Ok(BranchDeltaReport {
        from_branch: from_branch.to_string(),
        to_branch: to_branch.to_string(),
        from_oid,
        to_oid,
        added_files,
        modified_files,
        deleted_files,
        markdown_docs_changed,
        symbol_deltas,
    })
}

/// Exports a secret-masked single-file AI Markdown Knowledge Pack suitable for NotebookLM / offline RAG.
pub fn export_markdown_bundle(snapshot_id: &str, max_bytes: usize) -> Result<String, String> {
    validate_snapshot_id(snapshot_id)?;
    let budget = if max_bytes == 0 {
        DEFAULT_EXPORT_MAX_BYTES
    } else {
        max_bytes.clamp(512, MAX_EXPORT_BYTES_CAP)
    };

    let db_path = resolve_snapshot_db_path(snapshot_id)?;
    let conn = open_readonly_db(&db_path)?;
    let meta = load_meta_from_conn(&conn, &db_path)?;

    let short_oid: String = meta.commit_oid.chars().take(12).collect();
    let mut md = String::with_capacity(budget.min(64 * 1024));
    md.push_str(&format!(
        "# Repository Knowledge Pack: {} ({} @ {})\n\n",
        meta.repo_id, meta.branch, short_oid
    ));
    md.push_str("## Overview\n\n");
    md.push_str(&format!(
        "- **Snapshot ID**: `{}`\n- **Branch / Ref**: `{}`\n- **Commit OID**: `{}`\n- **Files Indexed**: {}\n- **Doc Sections**: {}\n- **Code Symbols**: {}\n- **Features / Routes**: {}\n- **Recent Commits**: {}\n\n",
        meta.snapshot_id,
        meta.branch,
        meta.commit_oid,
        meta.files_indexed,
        meta.docs_count,
        meta.symbols_count,
        meta.features_count,
        meta.commits_count
    ));

    md.push_str("## Architecture & Documentation\n\n");
    {
        let mut stmt = conn
            .prepare(
                "SELECT path, heading, line_number, excerpt FROM docs ORDER BY id ASC LIMIT 200",
            )
            .map_err(|e| format!("reading docs table failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| format!("iterating docs failed: {e}"))?;
        let mut any_doc = false;
        for row in rows {
            let (path, heading, line_no, excerpt) =
                row.map_err(|e| format!("decoding doc row: {e}"))?;
            any_doc = true;
            md.push_str(&format!("### {heading} (`{path}:{line_no}`)\n\n"));
            if !excerpt.trim().is_empty() {
                md.push_str(&excerpt);
                md.push_str("\n\n");
            }
        }
        if !any_doc {
            md.push_str("_No Markdown documentation sections indexed._\n\n");
        }
    }

    md.push_str("## Features, Routes & Commands\n\n");
    {
        let mut stmt = conn
            .prepare("SELECT path, feature_kind, name, line_number, detail FROM features ORDER BY id ASC LIMIT 200")
            .map_err(|e| format!("reading features table failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| format!("iterating features failed: {e}"))?;
        let mut any_feat = false;
        for row in rows {
            let (path, kind, name, line_no, detail) =
                row.map_err(|e| format!("decoding feature row: {e}"))?;
            any_feat = true;
            md.push_str(&format!(
                "- **[{kind}]** `{name}` (`{path}:{line_no}`) — {detail}\n"
            ));
        }
        if !any_feat {
            md.push_str("_No routes or command handlers detected._\n");
        }
        md.push('\n');
    }

    md.push_str("## Symbol Index\n\n");
    {
        let mut stmt = conn
            .prepare("SELECT path, name, kind, start_line, end_line FROM symbols ORDER BY path ASC, start_line ASC LIMIT 500")
            .map_err(|e| format!("reading symbols table failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| format!("iterating symbols failed: {e}"))?;
        let mut any_sym = false;
        for row in rows {
            let (path, name, kind, start_l, end_l) =
                row.map_err(|e| format!("decoding symbol row: {e}"))?;
            any_sym = true;
            md.push_str(&format!(
                "- `{name}` ({kind}) — `{path}:{start_l}-{end_l}`\n"
            ));
        }
        if !any_sym {
            md.push_str("_No code symbols indexed._\n");
        }
        md.push('\n');
    }

    md.push_str("## Recent Commits\n\n");
    {
        let mut stmt = conn
            .prepare(
                "SELECT short_oid, date, author, subject FROM commits ORDER BY id ASC LIMIT 30",
            )
            .map_err(|e| format!("reading commits table failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| format!("iterating commits failed: {e}"))?;
        for row in rows {
            let (soid, date, author, subject) =
                row.map_err(|e| format!("decoding commit row: {e}"))?;
            md.push_str(&format!("- `{soid}` ({date}, {author}): {subject}\n"));
        }
    }

    let clean = scrub_secrets_in_text(&md);
    Ok(truncate_utf8_bytes(&clean, budget))
}

fn validate_repo_dir(repo_dir: &Path) -> Result<(), String> {
    if !repo_dir.is_dir() {
        return Err(format!(
            "repository path '{}' is not an accessible directory",
            repo_dir.display()
        ));
    }
    Ok(())
}

fn validate_repo_id(repo_id: &str) -> Result<(), String> {
    if repo_id.is_empty() || repo_id.len() > 64 {
        return Err("repo_id length must be 1..=64 characters".to_string());
    }
    if !repo_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("repo_id may only contain ASCII alphanumeric, '-', and '_'".to_string());
    }
    Ok(())
}

fn validate_git_ref(git_ref: &str) -> Result<(), String> {
    let trimmed = git_ref.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("git branch/ref length must be 1..=128 characters".to_string());
    }
    if trimmed.starts_with('-')
        || trimmed.contains("..")
        || trimmed.contains("@{")
        || trimmed.contains("//")
        || trimmed.ends_with('/')
        || trimmed.ends_with(".lock")
    {
        return Err(format!("unsafe git ref '{git_ref}' rejected"));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
    {
        return Err(format!(
            "git ref '{git_ref}' contains disallowed characters"
        ));
    }
    Ok(())
}

fn validate_snapshot_id(snapshot_id: &str) -> Result<(), String> {
    if snapshot_id.is_empty() || snapshot_id.len() > 160 {
        return Err("snapshot_id length must be 1..=160 characters".to_string());
    }
    if !snapshot_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(format!(
            "invalid snapshot_id '{snapshot_id}': path separators and special characters are disallowed"
        ));
    }
    Ok(())
}

fn build_snapshot_id(repo_id: &str, branch: &str, commit_oid: &str) -> String {
    let safe_branch: String = branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    let short_oid: String = commit_oid.chars().take(12).collect();
    format!("{repo_id}__{safe_branch}__{short_oid}")
}

fn resolve_commit_oid(repo_dir: &Path, git_ref: &str) -> Result<String, String> {
    let spec = format!("{git_ref}^{{commit}}");
    let out = run_git_readonly(repo_dir, &["rev-parse", "--verify", &spec], 4096)?;
    let oid = String::from_utf8_lossy(&out).trim().to_string();
    if oid.len() != 40 || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "resolved invalid commit OID '{oid}' for ref '{git_ref}'"
        ));
    }
    Ok(oid)
}

fn list_tree_paths(repo_dir: &Path, commit_oid: &str) -> Result<(Vec<String>, bool), String> {
    let out = run_git_readonly(
        repo_dir,
        &["ls-tree", "-r", "--name-only", commit_oid],
        GIT_MAX_LIST_BYTES,
    )?;
    let text = String::from_utf8_lossy(&out);
    let mut paths = Vec::new();
    let mut truncated = false;
    for line in text.lines() {
        let p = line.trim();
        if p.is_empty() {
            continue;
        }
        if paths.len() >= MAX_SNAPSHOT_FILES {
            truncated = true;
            break;
        }
        paths.push(p.to_string());
    }
    Ok((paths, truncated))
}

fn read_git_blob_bounded(
    repo_dir: &Path,
    commit_oid: &str,
    rel_path: &str,
) -> Result<Option<Vec<u8>>, String> {
    if rel_path.starts_with('-') || rel_path.contains('\0') {
        return Ok(None);
    }
    let spec = format!("{commit_oid}:{rel_path}");
    let (bytes, truncated) = run_git_readonly_bounded(repo_dir, &["show", &spec], MAX_BLOB_BYTES)?;
    if truncated {
        return Ok(None);
    }
    if bytes.contains(&0) {
        return Ok(None);
    }
    Ok(Some(bytes))
}

fn read_recent_commits(
    repo_dir: &Path,
    commit_oid: &str,
    max_count: usize,
) -> Result<Vec<CommitSummary>, String> {
    let n_str = max_count.to_string();
    let out = run_git_readonly(
        repo_dir,
        &[
            "log",
            "-n",
            &n_str,
            "--date=iso-strict",
            "--format=%H%x1f%an%x1f%ad%x1f%s",
            commit_oid,
        ],
        256 * 1024,
    )?;
    let text = String::from_utf8_lossy(&out);
    let mut commits = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.splitn(4, '\x1f').collect();
        if parts.len() < 4 {
            continue;
        }
        let oid = parts[0].trim().to_string();
        let short_oid: String = oid.chars().take(8).collect();
        commits.push(CommitSummary {
            oid,
            short_oid,
            author: scrub_secrets_in_text(parts[1].trim()),
            date: parts[2].trim().to_string(),
            subject: scrub_secrets_in_text(parts[3].trim()),
        });
    }
    Ok(commits)
}

fn is_binary_or_ignored_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    if lower.starts_with("node_modules/")
        || lower.starts_with("target/")
        || lower.starts_with(".git/")
        || lower.starts_with("dist/")
        || lower.ends_with(".min.js")
    {
        return true;
    }
    for ext in [
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico", ".pdf", ".exe", ".dll", ".pdb", ".so",
        ".dylib", ".wasm", ".zip", ".gz", ".tar", ".7z", ".woff", ".woff2", ".ttf", ".otf",
        ".sqlite", ".sqlite3", ".db", ".lock",
    ] {
        if lower.ends_with(ext) {
            return true;
        }
    }
    false
}

fn is_markdown_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".mdx")
}

fn extract_markdown_sections(path: &str, text: &str) -> Vec<DocSection> {
    let mut sections: Vec<DocSection> = Vec::new();
    let mut active_heading: Option<(String, usize, usize, Vec<String>)> = None;

    let flush = |active: Option<(String, usize, usize, Vec<String>)>, out: &mut Vec<DocSection>| {
        if let Some((heading, level, line_no, body_lines)) = active {
            let joined = body_lines.join(" ");
            out.push(DocSection {
                path: path.to_string(),
                heading,
                level,
                line_number: line_no,
                excerpt: truncate_chars(joined.trim(), 400),
            });
        }
    };

    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            let title = trimmed[hashes..].trim();
            if (1..=4).contains(&hashes) && !title.is_empty() {
                flush(active_heading.take(), &mut sections);
                active_heading = Some((title.to_string(), hashes, idx + 1, Vec::new()));
                continue;
            }
        }
        if let Some((_, _, _, ref mut lines_acc)) = active_heading
            && !trimmed.is_empty()
            && !trimmed.starts_with("```")
            && lines_acc.len() < 8
        {
            lines_acc.push(trimmed.to_string());
        }
    }
    flush(active_heading, &mut sections);
    sections
}

fn ts_language_for_path(path: &str) -> Option<TsLanguage> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".rs") {
        Some(tree_sitter_rust::LANGUAGE.into())
    } else if lower.ends_with(".ts") {
        Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
    } else if lower.ends_with(".tsx") || lower.ends_with(".js") || lower.ends_with(".jsx") {
        Some(tree_sitter_typescript::LANGUAGE_TSX.into())
    } else if lower.ends_with(".py") {
        Some(tree_sitter_python::LANGUAGE.into())
    } else if lower.ends_with(".cs") {
        Some(tree_sitter_c_sharp::LANGUAGE.into())
    } else {
        None
    }
}

fn extract_symbols_for_source(
    path: &str,
    source: &str,
    ts_lang: &TsLanguage,
) -> Vec<LibrarySymbol> {
    let mut parser = Parser::new();
    if parser.set_language(ts_lang).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut visited = 0usize;
    walk_ast_symbols(
        tree.root_node(),
        source.as_bytes(),
        path,
        0,
        &mut visited,
        &mut out,
    );
    out
}

fn walk_ast_symbols(
    node: Node<'_>,
    src: &[u8],
    path: &str,
    depth: usize,
    visited: &mut usize,
    out: &mut Vec<LibrarySymbol>,
) {
    if depth > MAX_AST_DEPTH || *visited >= MAX_AST_NODES || out.len() >= 500 {
        return;
    }
    *visited += 1;

    if let Some(sym_kind) = classify_symbol_kind(node.kind())
        && let Some(name_node) = node.child_by_field_name("name")
        && let Ok(raw_name) = name_node.utf8_text(src)
    {
        let name = raw_name.trim();
        if !name.is_empty() {
            out.push(LibrarySymbol {
                path: path.to_string(),
                name: name.to_string(),
                kind: sym_kind.to_string(),
                start_line: node.start_position().row + 1,
                end_line: node.end_position().row + 1,
            });
        }
    }

    let count = node.child_count();
    for i in 0..count {
        if let Some(child) = node.child(i) {
            walk_ast_symbols(child, src, path, depth + 1, visited, out);
        }
    }
}

fn classify_symbol_kind(node_kind: &str) -> Option<&'static str> {
    match node_kind {
        "function_item"
        | "function_declaration"
        | "method_definition"
        | "function_definition"
        | "method_declaration"
        | "local_function_statement" => Some("function"),
        "struct_item" | "struct_declaration" => Some("struct"),
        "enum_item" | "enum_declaration" => Some("enum"),
        "trait_item" => Some("trait"),
        "interface_declaration" => Some("interface"),
        "class_declaration" | "class_definition" => Some("class"),
        "type_item" | "type_alias_declaration" | "record_declaration" => Some("type"),
        _ => None,
    }
}

fn extract_features_from_text(path: &str, source: &str) -> Vec<LibraryFeature> {
    let mut out = Vec::new();
    let lines: Vec<&str> = source.lines().collect();

    for (idx, &raw_line) in lines.iter().enumerate() {
        if out.len() >= 100 {
            break;
        }
        let trimmed = raw_line.trim();
        let line_no = idx + 1;

        if trimmed.starts_with("#[tauri::command") {
            let next_fn = lines
                .get(idx + 1)
                .and_then(|l| extract_rust_fn_name(l))
                .unwrap_or("tauri_command");
            out.push(LibraryFeature {
                path: path.to_string(),
                feature_kind: "ipc_command".to_string(),
                name: next_fn.to_string(),
                line_number: line_no,
                detail: truncate_chars(trimmed, 120),
            });
            continue;
        }

        for marker in [
            ".route(\"",
            "app.get(\"",
            "app.post(\"",
            "app.put(\"",
            "app.delete(\"",
            "router.get(\"",
            "router.post(\"",
            "#[get(\"",
            "#[post(\"",
            "@app.get(\"",
            "@app.post(\"",
        ] {
            if let Some(route) = extract_route_for_marker(trimmed, marker) {
                out.push(LibraryFeature {
                    path: path.to_string(),
                    feature_kind: "http_route".to_string(),
                    name: route.to_string(),
                    line_number: line_no,
                    detail: truncate_chars(trimmed, 140),
                });
                break;
            }
        }
    }
    out
}

fn extract_route_for_marker<'a>(trimmed: &'a str, marker: &str) -> Option<&'a str> {
    let pos = trimmed.find(marker)?;
    let after = &trimmed[pos + marker.len()..];
    let end_q = after.find('"')?;
    let route = &after[..end_q];
    route.starts_with('/').then_some(route)
}

fn extract_rust_fn_name(line: &str) -> Option<&str> {
    let pos = line.find("fn ")?;
    let after = &line[pos + 3..];
    let end = after.find(['(', '<', ' '])?;
    let name = after[..end].trim();
    if name.is_empty() { None } else { Some(name) }
}

fn read_symbols_at_oid(
    repo_dir: &Path,
    oid: &str,
    path: &str,
    ts_lang: &TsLanguage,
) -> Result<BTreeMap<String, String>, String> {
    let Some(bytes) = read_git_blob_bounded(repo_dir, oid, path)? else {
        return Ok(BTreeMap::new());
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(BTreeMap::new());
    };
    let mut map = BTreeMap::new();
    for sym in extract_symbols_for_source(path, &text, ts_lang) {
        map.insert(sym.name, sym.kind);
    }
    Ok(map)
}

fn scrub_secrets_in_text(input: &str) -> String {
    let mut scrubbed_lines = Vec::new();
    for line in input.lines() {
        if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----") {
            scrubbed_lines.push("[REDACTED_PRIVATE_KEY_HEADER]".to_string());
            continue;
        }
        let mut current = line.to_string();
        for tok in line.split(|c: char| {
            c.is_whitespace() || matches!(c, '"' | '\'' | '=' | ':' | ',' | ';' | '(' | ')')
        }) {
            if looks_like_secret_token(tok) {
                let replacement = crate::sec_api::redact_secret_token(tok);
                current = crate::ai::scrub_secret(&current, Some(tok));
                current = current.replace("[REDACTED_KEY]", &replacement);
            }
        }
        scrubbed_lines.push(current);
    }
    let mut out = scrubbed_lines.join("\n");
    if input.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn looks_like_secret_token(tok: &str) -> bool {
    if tok.len() < 18 {
        return false;
    }
    (tok.starts_with("AKIA")
        && tok.len() == 20
        && tok
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
        || (tok.starts_with("ghp_") && tok.len() >= 24)
        || (tok.starts_with("github_pat_") && tok.len() >= 30)
        || (tok.starts_with("AIza") && tok.len() == 39)
        || (tok.starts_with("sk-ant-") && tok.len() >= 24)
        || (tok.starts_with("sk-proj-") && tok.len() >= 24)
}

fn ensure_library_dir() -> Result<PathBuf, String> {
    let dir = crate::runtime::resolve_qa_data_subdir("repo-library")?;
    fs::create_dir_all(&dir).map_err(|err| {
        format!(
            "failed creating repo-library directory '{}': {err}",
            dir.display()
        )
    })?;
    Ok(dir)
}

fn resolve_snapshot_db_path(snapshot_id: &str) -> Result<PathBuf, String> {
    validate_snapshot_id(snapshot_id)?;
    let dir = crate::runtime::resolve_qa_data_subdir("repo-library")?;
    let path = dir.join(format!("{snapshot_id}.sqlite"));
    if !path.is_file() {
        return Err(format!(
            "repo library snapshot '{snapshot_id}' does not exist at '{}'",
            path.display()
        ));
    }
    Ok(path)
}

fn open_readonly_db(path: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|err| {
        format!(
            "failed opening snapshot SQLite DB '{}': {err}",
            path.display()
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn persist_snapshot_sqlite(
    db_path: &Path,
    meta: &RepoLibrarySnapshotMeta,
    files: &[(String, usize, String)],
    docs: &[DocSection],
    symbols: &[LibrarySymbol],
    features: &[LibraryFeature],
    commits: &[CommitSummary],
) -> Result<(), String> {
    let mut conn = Connection::open(db_path)
        .map_err(|err| format!("failed creating snapshot DB '{}': {err}", db_path.display()))?;

    conn.execute_batch(
        r#"
        CREATE TABLE snapshot_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE docs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            path TEXT NOT NULL,
            heading TEXT NOT NULL,
            level INTEGER NOT NULL,
            line_number INTEGER NOT NULL,
            excerpt TEXT NOT NULL
        );
        CREATE TABLE symbols (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            path TEXT NOT NULL,
            name TEXT NOT NULL,
            kind TEXT NOT NULL,
            start_line INTEGER NOT NULL,
            end_line INTEGER NOT NULL
        );
        CREATE TABLE features (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            path TEXT NOT NULL,
            feature_kind TEXT NOT NULL,
            name TEXT NOT NULL,
            line_number INTEGER NOT NULL,
            detail TEXT NOT NULL
        );
        CREATE TABLE commits (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            oid TEXT NOT NULL,
            short_oid TEXT NOT NULL,
            author TEXT NOT NULL,
            date TEXT NOT NULL,
            subject TEXT NOT NULL
        );
        CREATE TABLE library_entries (
            id INTEGER PRIMARY KEY,
            kind TEXT NOT NULL,
            path TEXT NOT NULL,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            line_hint INTEGER
        );
        CREATE VIRTUAL TABLE library_fts USING fts5(
            kind,
            path,
            title,
            body,
            tokenize = 'unicode61'
        );
        "#,
    )
    .map_err(|err| format!("initializing snapshot SQLite schema failed: {err}"))?;

    let tx = conn
        .transaction()
        .map_err(|err| format!("starting SQLite transaction failed: {err}"))?;

    let meta_json = serde_json::to_string(meta)
        .map_err(|err| format!("serializing snapshot metadata failed: {err}"))?;
    tx.execute(
        "INSERT INTO snapshot_meta (key, value) VALUES ('meta_json', ?1)",
        params![meta_json],
    )
    .map_err(|err| format!("writing snapshot metadata failed: {err}"))?;

    let mut next_entry_id: i64 = 1;
    let mut insert_fts_entry = |kind: &str,
                                path: &str,
                                title: &str,
                                body: &str,
                                line_hint: Option<usize>|
     -> Result<(), String> {
        let row_id = next_entry_id;
        next_entry_id += 1;
        let lh = line_hint.map(|n| n as i64);
        tx.execute(
            "INSERT INTO library_entries (id, kind, path, title, body, line_hint)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![row_id, kind, path, title, body, lh],
        )
        .map_err(|e| format!("inserting library_entries failed: {e}"))?;
        tx.execute(
            "INSERT INTO library_fts (rowid, kind, path, title, body)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            params![row_id, kind, path, title, body],
        )
        .map_err(|e| format!("inserting library_fts failed: {e}"))?;
        Ok(())
    };

    for doc in docs {
        tx.execute(
            "INSERT INTO docs (path, heading, level, line_number, excerpt) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![doc.path, doc.heading, doc.level as i64, doc.line_number as i64, doc.excerpt],
        )
        .map_err(|e| format!("inserting doc section failed: {e}"))?;
        insert_fts_entry(
            "doc",
            &doc.path,
            &doc.heading,
            &doc.excerpt,
            Some(doc.line_number),
        )?;
    }

    for sym in symbols {
        tx.execute(
            "INSERT INTO symbols (path, name, kind, start_line, end_line) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![sym.path, sym.name, sym.kind, sym.start_line as i64, sym.end_line as i64],
        )
        .map_err(|e| format!("inserting symbol failed: {e}"))?;
        let desc = format!(
            "{} {} defined in {} (lines {}-{})",
            sym.kind, sym.name, sym.path, sym.start_line, sym.end_line
        );
        insert_fts_entry("symbol", &sym.path, &sym.name, &desc, Some(sym.start_line))?;
    }

    for feat in features {
        tx.execute(
            "INSERT INTO features (path, feature_kind, name, line_number, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![feat.path, feat.feature_kind, feat.name, feat.line_number as i64, feat.detail],
        )
        .map_err(|e| format!("inserting feature failed: {e}"))?;
        insert_fts_entry(
            "feature",
            &feat.path,
            &feat.name,
            &feat.detail,
            Some(feat.line_number),
        )?;
    }

    for (path, byte_len, preview) in files {
        let file_title = path.rsplit('/').next().unwrap_or(path.as_str());
        let body = format!("File {path} ({byte_len} bytes)\n{preview}");
        insert_fts_entry("file", path, file_title, &body, Some(1))?;
    }

    for c in commits {
        tx.execute(
            "INSERT INTO commits (oid, short_oid, author, date, subject) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![c.oid, c.short_oid, c.author, c.date, c.subject],
        )
        .map_err(|e| format!("inserting commit failed: {e}"))?;
        let body = format!(
            "Commit {} by {} on {}: {}",
            c.short_oid, c.author, c.date, c.subject
        );
        insert_fts_entry("commit", &c.short_oid, &c.subject, &body, None)?;
    }

    tx.commit()
        .map_err(|err| format!("committing snapshot SQLite DB failed: {err}"))?;
    Ok(())
}

fn read_snapshot_meta_from_db(db_path: &Path) -> Result<RepoLibrarySnapshotMeta, String> {
    let conn = open_readonly_db(db_path)?;
    load_meta_from_conn(&conn, db_path)
}

fn load_meta_from_conn(
    conn: &Connection,
    db_path: &Path,
) -> Result<RepoLibrarySnapshotMeta, String> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM snapshot_meta WHERE key = 'meta_json'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("reading snapshot_meta from '{}': {e}", db_path.display()))?;
    let json = raw.ok_or_else(|| format!("missing meta_json in '{}'", db_path.display()))?;
    let mut meta: RepoLibrarySnapshotMeta = serde_json::from_str(&json)
        .map_err(|e| format!("malformed meta_json in '{}': {e}", db_path.display()))?;
    meta.db_path = db_path.display().to_string();
    Ok(meta)
}

fn tokenize_question_terms(question: &str) -> Vec<String> {
    const STOPWORDS: &[&str] = &[
        "how", "does", "what", "where", "when", "why", "who", "which", "the", "and", "for", "with",
        "from", "into", "that", "this", "are", "was", "were", "can", "could", "about", "show",
        "tell", "explain",
    ];
    let mut terms = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in question.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        let lower = raw.to_ascii_lowercase();
        if lower.len() < 2 || STOPWORDS.contains(&lower.as_str()) {
            continue;
        }
        if seen.insert(lower.clone()) {
            terms.push(lower);
            if terms.len() >= 12 {
                break;
            }
        }
    }
    terms
}

fn synthesize_grounded_summary(
    meta: &RepoLibrarySnapshotMeta,
    question: &str,
    terms: &[String],
    citations: &[LibraryCitation],
) -> String {
    if citations.is_empty() {
        return format!(
            "No indexed entries in snapshot '{}' ({}@{}) matched '{}'.",
            meta.snapshot_id,
            meta.repo_id,
            meta.branch,
            question.trim()
        );
    }

    let top_refs: Vec<String> = citations
        .iter()
        .take(4)
        .map(|c| match c.line_hint {
            Some(line) => format!("[{}] {} ({}:{})", c.kind, c.title, c.path, line),
            None => format!("[{}] {} ({})", c.kind, c.title, c.path),
        })
        .collect();

    format!(
        "Grounded in snapshot '{}' (branch '{}', commit {}): matched {} citation(s) for terms [{}]. Top evidence: {}.",
        meta.snapshot_id,
        meta.branch,
        &meta.commit_oid[..8.min(meta.commit_oid.len())],
        citations.len(),
        terms.join(", "),
        top_refs.join("; ")
    )
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}...")
    } else {
        collected
    }
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let suffix = "\n\n...[truncated to max_bytes]...\n";
    let target_len = max_bytes.saturating_sub(suffix.len());
    let mut cut = target_len.min(s.len());
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}{suffix}", &s[..cut])
}

fn run_git_readonly(repo_dir: &Path, args: &[&str], max_bytes: usize) -> Result<Vec<u8>, String> {
    let (bytes, truncated) = run_git_readonly_bounded(repo_dir, args, max_bytes)?;
    if truncated {
        return Err(format!("git output exceeded {max_bytes} byte limit"));
    }
    Ok(bytes)
}

fn run_git_readonly_bounded(
    repo_dir: &Path,
    args: &[&str],
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), String> {
    let git_exe = std::env::var_os("PATH")
        .and_then(|paths| {
            let repo_canon = repo_dir.canonicalize().ok();
            std::env::split_paths(&paths)
                .filter(|dir| {
                    repo_canon
                        .as_ref()
                        .is_none_or(|rc| dir.canonicalize().ok().as_ref() != Some(rc))
                })
                .map(|dir| dir.join(if cfg!(windows) { "git.exe" } else { "git" }))
                .find(|p| p.is_file())
        })
        .ok_or_else(|| "git executable not found on PATH".to_string())?;
    let mut cmd = Command::new(git_exe);
    crate::runtime::hide_console(&mut cmd);
    crate::runtime::apply_sanitized_env(&mut cmd);
    cmd.current_dir(repo_dir)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=NUL",
            "-c",
            "diff.external=",
            "-c",
            "core.pager=cat",
            "-c",
            "color.ui=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_ALLOW_PROTOCOL", "");

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("failed spawning git in '{}': {err}", repo_dir.display()))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "failed capturing git stdout".to_string())?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| "failed capturing git stderr".to_string())?;

    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout
            .by_ref()
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut buf);
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.by_ref().take(16 * 1024).read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(GIT_CMD_TIMEOUT_SECS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err("git read-only command timed out".to_string());
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_handle.join();
                let _ = err_handle.join();
                return Err(format!("waiting on git process failed: {err}"));
            }
        }
    };

    let mut out_bytes = out_handle.join().unwrap_or_default();
    let err_bytes = err_handle.join().unwrap_or_default();

    let truncated = out_bytes.len() > max_bytes;
    if truncated {
        out_bytes.truncate(max_bytes);
    }

    if !status.success() && !truncated {
        let err_msg = String::from_utf8_lossy(&err_bytes);
        return Err(format!("git command failed: {}", err_msg.trim()));
    }

    Ok((out_bytes, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_queries_compares_and_exports_multi_branch_repo_without_checkout() {
        let unique_suffix = format!("{}_{}", std::process::id(), crate::runtime::epoch_ms_now());
        let temp_repo = std::env::temp_dir().join(format!("qa_forge_repolib_{unique_suffix}"));
        fs::create_dir_all(temp_repo.join("src")).expect("create temp repo src");
        fs::create_dir_all(temp_repo.join("docs")).expect("create temp repo docs");

        let git = |args: &[&str]| {
            let mut cmd = Command::new("git");
            crate::runtime::apply_sanitized_env(&mut cmd);
            cmd.current_dir(&temp_repo).args(args);
            let out = cmd.output().expect("git exec");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };

        git(&["init"]);
        git(&["config", "user.email", "qa@example.local"]);
        git(&["config", "user.name", "QA Architect"]);
        git(&["checkout", "-b", "main"]);

        let synthetic_aws = format!("AKIA{}", "IOSFODNN7EXAMPLE");
        fs::write(
            temp_repo.join("docs/ARCHITECTURE.md"),
            format!(
                "# Billing Engine Architecture\n\nInvoices are validated deterministically before ledger posting.\nSample key {synthetic_aws} must be masked.\n"
            ),
        )
        .expect("write doc");
        fs::write(
            temp_repo.join("src/lib.rs"),
            r#"pub struct InvoiceLedger {
    pub total_cents: i64,
}

pub fn calculate_invoice_total(subtotal: i64, tax: i64) -> i64 {
    subtotal + tax
}
"#,
        )
        .expect("write main lib.rs");

        git(&["add", "."]);
        git(&["commit", "-m", "initial billing engine on main"]);

        // Create feature branch with an added function and updated doc, then switch back to main
        // so scanning 'feature' proves scan_branch_snapshot reads git objects without checkout!
        git(&["checkout", "-b", "feature"]);
        fs::write(
            temp_repo.join("docs/REBATES.md"),
            "# Rebate Rules\n\nSeasonal rebates apply a tiered discount cap.\n",
        )
        .expect("write feature doc");
        fs::write(
            temp_repo.join("src/lib.rs"),
            r#"pub struct InvoiceLedger {
    pub total_cents: i64,
}

pub fn calculate_invoice_total(subtotal: i64, tax: i64) -> i64 {
    subtotal + tax
}

#[tauri::command]
pub fn apply_rebate_discount(total: i64, discount: i64) -> i64 {
    (total - discount).max(0)
}
"#,
        )
        .expect("write feature lib.rs");
        git(&["add", "."]);
        git(&["commit", "-m", "add rebate discount handler"]);
        git(&["checkout", "main"]);

        let branches = list_repo_branches(&temp_repo).expect("list branches");
        assert!(branches.contains(&"main".to_string()));
        assert!(branches.contains(&"feature".to_string()));

        let repo_id = format!("testrepo_{}", std::process::id());
        let main_snap =
            scan_branch_snapshot(&temp_repo, &repo_id, "main").expect("scan main snapshot");
        let feat_snap =
            scan_branch_snapshot(&temp_repo, &repo_id, "feature").expect("scan feature snapshot");

        assert!(
            feat_snap
                .symbols
                .iter()
                .any(|s| s.name == "apply_rebate_discount")
        );
        assert!(
            feat_snap
                .features
                .iter()
                .any(|f| f.name == "apply_rebate_discount")
        );

        let listed = list_snapshots().expect("list snapshots");
        assert!(
            listed
                .iter()
                .any(|m| m.snapshot_id == feat_snap.meta.snapshot_id)
        );

        let answer = query_snapshot(
            &feat_snap.meta.snapshot_id,
            "How does rebate discount work?",
            8,
        )
        .expect("query snapshot");
        assert!(!answer.citations.is_empty());
        assert!(
            answer
                .citations
                .iter()
                .any(|c| c.title.contains("Rebate") || c.title.contains("apply_rebate_discount"))
        );

        let delta = compare_branches(&temp_repo, "main", "feature").expect("compare branches");
        assert_eq!(delta.added_files, vec!["docs/REBATES.md".to_string()]);
        assert_eq!(delta.modified_files, vec!["src/lib.rs".to_string()]);
        assert_eq!(
            delta.markdown_docs_changed,
            vec!["docs/REBATES.md".to_string()]
        );
        assert!(
            delta
                .symbol_deltas
                .iter()
                .any(|d| d.name == "apply_rebate_discount" && d.change == "added")
        );

        let bundle =
            export_markdown_bundle(&main_snap.meta.snapshot_id, 64 * 1024).expect("export bundle");
        assert!(bundle.contains("Billing Engine Architecture"));
        assert!(bundle.contains("calculate_invoice_total"));
        assert!(
            !bundle.contains(&synthetic_aws),
            "exported markdown bundle leaked plaintext AWS key!"
        );
        assert!(bundle.contains("[REDACTED]"));

        // Clean up test artifacts
        let _ = fs::remove_file(&main_snap.meta.db_path);
        let _ = fs::remove_file(&feat_snap.meta.db_path);
        let _ = fs::remove_dir_all(&temp_repo);
    }
}
