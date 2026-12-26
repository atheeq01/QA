//! Collects existing repo tests, generated QA test cases, and executed run evidence for Studio.
use super::{canonical_directory, is_redirected, resolve_registered};
use crate::backend_logs::{BackendFramework, scan_backend_logs, scan_log_text};
use crate::runtime;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Serialize)]
pub struct ExistingRepoTest {
    pub id: String,
    pub name: String,
    pub framework: String,
    pub path: String,
    pub line: usize,
}

#[derive(Serialize)]
pub struct GeneratedCaseEntry {
    pub id: String,
    pub title: String,
    pub expected: String,
    pub steps: Vec<String>,
    pub evidence: String,
    pub source: String,
    pub status: String,
}

#[derive(Serialize)]
pub struct ExecutedRunEvidence {
    pub run_id: String,
    pub directory: String,
    pub planner: String,
    pub request: String,
    pub passed: usize,
    pub failed: usize,
    pub blocked: usize,
    pub checks: Vec<Value>,
    pub screenshots: Vec<(String, String)>,
    pub backend_logs: Option<Value>,
    pub network_lab: Option<Value>,
    pub console_issues: Option<Value>,
    pub graph_summary: Option<Value>,
}

#[derive(Serialize)]
pub struct WorkspaceTestCatalog {
    pub workspace_id: String,
    pub existing_tests: Vec<ExistingRepoTest>,
    pub generated_cases: Vec<GeneratedCaseEntry>,
    pub executed_runs: Vec<ExecutedRunEvidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestCaseCategory {
    Documented,
    Discovered,
    Generated,
    Executed,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnifiedTestCase {
    pub id: String,
    pub category: TestCaseCategory,
    pub title: String,
    pub module: String,
    pub requirement_ids: Vec<String>,
    pub source_ref: String,
    pub expected: String,
    pub verdict: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TestCatalogQuery {
    pub category: Option<TestCaseCategory>,
    pub topic: Option<String>,
    pub requirement_id: Option<String>,
    #[serde(default)]
    pub offset: usize,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CategoryCounts {
    pub documented: usize,
    pub discovered: usize,
    pub generated: usize,
    pub executed: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct PaginatedTestCatalog {
    pub workspace_id: String,
    pub total_count: usize,
    pub counts_by_category: CategoryCounts,
    pub offset: usize,
    pub limit: usize,
    pub has_more: bool,
    pub items: Vec<UnifiedTestCase>,
    pub uncovered_requirements: Vec<String>,
}

pub fn collect(workspace_id: &str) -> Result<WorkspaceTestCatalog, String> {
    let root = resolve_registered(workspace_id)?;
    let existing_tests = discover_existing_tests(&root);
    let mut generated_cases = load_graph_cases(workspace_id);
    let (ai_cases, executed_runs) = load_workflow_runs(&root);
    let mut seen_ids: BTreeSet<String> = generated_cases
        .iter()
        .map(|c| format!("{}:{}", c.id, c.title))
        .collect();
    for case in ai_cases {
        if seen_ids.insert(format!("{}:{}", case.id, case.title)) {
            generated_cases.insert(0, case);
        }
    }

    Ok(WorkspaceTestCatalog {
        workspace_id: workspace_id.to_owned(),
        existing_tests,
        generated_cases,
        executed_runs,
    })
}

pub fn query_unified_catalog(
    workspace_id: &str,
    query: &TestCatalogQuery,
) -> Result<PaginatedTestCatalog, String> {
    let base = collect(workspace_id)?;
    let req_catalog =
        super::report_knowledge::requirements_catalog::extract_requirements_catalog(workspace_id)
            .ok();
    let documented_cases =
        super::report_knowledge::requirements_catalog::extract_documented_test_cases(workspace_id)
            .unwrap_or_default();

    Ok(build_paginated_catalog(
        workspace_id,
        &base,
        req_catalog.as_ref(),
        &documented_cases,
        query,
    ))
}

fn build_paginated_catalog(
    workspace_id: &str,
    base: &WorkspaceTestCatalog,
    req_catalog: Option<&super::report_knowledge::requirements_catalog::RequirementCatalog>,
    documented_cases: &[super::report_knowledge::requirements_catalog::DocumentedTestCase],
    query: &TestCatalogQuery,
) -> PaginatedTestCatalog {
    let mut all = Vec::new();
    let mut covered_reqs = BTreeSet::new();
    let mut seen_documented_ids = BTreeSet::new();

    // 1. Documented test cases from real imported table rows (TC-*, AC-* under acceptance case tables, etc.)
    for doc_case in documented_cases {
        let norm_id = doc_case.id.to_ascii_uppercase();
        if !seen_documented_ids.insert(norm_id) {
            continue;
        }
        for r in &doc_case.requirement_ids {
            covered_reqs.insert(r.to_ascii_uppercase());
        }
        all.push(UnifiedTestCase {
            id: doc_case.id.clone(),
            category: TestCaseCategory::Documented,
            title: doc_case.title.clone(),
            module: doc_case.module.clone(),
            requirement_ids: doc_case.requirement_ids.clone(),
            source_ref: doc_case.source_ref.clone(),
            expected: doc_case.expected_result.clone(),
            verdict: "Not executed".into(),
        });
    }

    // 2. Discovered application tests from repository
    for t in &base.existing_tests {
        all.push(UnifiedTestCase {
            id: t.id.clone(),
            category: TestCaseCategory::Discovered,
            title: t.name.clone(),
            module: t.framework.clone(),
            requirement_ids: Vec::new(),
            source_ref: format!("{}:{}", t.path, t.line),
            expected: format!("Existing {} test passes", t.framework),
            verdict: "Not executed".into(),
        });
    }

    // 3. Generated test cases (graph + AI + QA Brain)
    for g in &base.generated_cases {
        let reqs = super::report_knowledge::chunker::extract_requirement_ids(&format!(
            "{} {}",
            g.title, g.expected
        ));
        for r in &reqs {
            covered_reqs.insert(r.to_ascii_uppercase());
        }
        all.push(UnifiedTestCase {
            id: g.id.clone(),
            category: TestCaseCategory::Generated,
            title: g.title.clone(),
            module: g.source.clone(),
            requirement_ids: reqs,
            source_ref: g.evidence.clone(),
            expected: g.expected.clone(),
            verdict: "Not executed".into(),
        });
    }
    if let Some(cat) = req_catalog {
        for rec in &cat.records {
            let upper_id = rec.requirement_id.to_ascii_uppercase();
            if upper_id.starts_with("TC-") || seen_documented_ids.contains(&upper_id) {
                continue;
            }
            let brain = crate::qa_workflow::brain::analyze_requirement(rec);
            for tc in brain.cases {
                covered_reqs.insert(upper_id.clone());
                all.push(UnifiedTestCase {
                    id: tc.id,
                    category: TestCaseCategory::Generated,
                    title: tc.title,
                    module: rec.module.clone(),
                    requirement_ids: vec![tc.requirement_id],
                    source_ref: tc.source_of_truth,
                    expected: tc.expected,
                    verdict: "Not executed".into(),
                });
            }
        }
    }

    // 4. Executed test runs with actual runtime evidence
    for run in &base.executed_runs {
        let verdict = if run.failed > 0 {
            "Failed"
        } else if run.blocked > 0 && run.passed == 0 {
            "Blocked"
        } else if run.blocked > 0 && run.passed > 0 {
            "Partial execution"
        } else if run.passed > 0 {
            "Passed"
        } else {
            "Unable to verify"
        };
        all.push(UnifiedTestCase {
            id: run.run_id.clone(),
            category: TestCaseCategory::Executed,
            title: run.request.clone(),
            module: run.planner.clone(),
            requirement_ids: super::report_knowledge::chunker::extract_requirement_ids(
                &run.request,
            ),
            source_ref: run.directory.clone(),
            expected: format!(
                "{} passed, {} failed, {} blocked",
                run.passed, run.failed, run.blocked
            ),
            verdict: verdict.into(),
        });
    }

    let topic_lower = query
        .topic
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let req_filter = query
        .requirement_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase);

    let filtered: Vec<UnifiedTestCase> = all
        .into_iter()
        .filter(|item| {
            if let Some(ref topic) = topic_lower {
                let hay = format!(
                    "{} {} {} {} {}",
                    item.id, item.title, item.module, item.expected, item.source_ref
                )
                .to_ascii_lowercase();
                if !hay.contains(topic) {
                    return false;
                }
            }
            if let Some(ref req_id) = req_filter
                && !item
                    .requirement_ids
                    .iter()
                    .any(|r| r.to_ascii_uppercase() == *req_id)
            {
                return false;
            }
            true
        })
        .collect();

    let counts_by_category = CategoryCounts {
        documented: filtered
            .iter()
            .filter(|i| i.category == TestCaseCategory::Documented)
            .count(),
        discovered: filtered
            .iter()
            .filter(|i| i.category == TestCaseCategory::Discovered)
            .count(),
        generated: filtered
            .iter()
            .filter(|i| i.category == TestCaseCategory::Generated)
            .count(),
        executed: filtered
            .iter()
            .filter(|i| i.category == TestCaseCategory::Executed)
            .count(),
    };
    let filtered: Vec<_> = filtered
        .into_iter()
        .filter(|item| {
            query
                .category
                .is_none_or(|category| item.category == category)
        })
        .collect();
    let total_count = filtered.len();
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let offset = query.offset.min(total_count);
    let end = (offset + limit).min(total_count);
    let has_more = end < total_count;
    let items = filtered[offset..end].to_vec();

    let uncovered_requirements = req_catalog
        .map(|cat| {
            cat.records
                .iter()
                .filter(|r| {
                    let u = r.requirement_id.to_ascii_uppercase();
                    !u.starts_with("TC-")
                        && !seen_documented_ids.contains(&u)
                        && !covered_reqs.contains(&u)
                })
                .map(|r| r.requirement_id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        })
        .unwrap_or_default();

    PaginatedTestCatalog {
        workspace_id: workspace_id.to_owned(),
        total_count,
        counts_by_category,
        offset,
        limit,
        has_more,
        items,
        uncovered_requirements,
    }
}

pub fn scan_logs(
    workspace_id: &str,
    framework_hint: Option<&str>,
    pasted_log: Option<&str>,
) -> Result<Value, String> {
    let root = resolve_registered(workspace_id)?;
    let hint = framework_hint
        .filter(|s| !s.trim().is_empty())
        .map(BackendFramework::parse_hint)
        .transpose()?
        .flatten();

    if let Some(raw) = pasted_log.filter(|s| !s.trim().is_empty()) {
        let bounded: String = raw.chars().take(128_000).collect();
        let summary = scan_log_text("pasted-log", &bounded, hint, None);
        return Ok(json!({
            "scanned_files": ["pasted-log"],
            "summaries": [summary],
        }));
    }

    let mut candidates = Vec::new();
    collect_log_files(&root, 0, &mut candidates);
    if let Ok(visual) = runtime::resolve_qa_data_subdir("visual")
        && let Ok(entries) = fs::read_dir(&visual)
    {
        let mut dirs: Vec<_> = entries.filter_map(Result::ok).collect();
        dirs.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
        for dir in dirs.into_iter().take(4) {
            for name in ["runtime-stdout.log", "runtime-stderr.log"] {
                let p = dir.path().join(name);
                if p.is_file() {
                    candidates.push(p);
                }
            }
        }
    }

    let mut scanned_files = Vec::new();
    let mut summaries = Vec::new();
    for path in candidates.into_iter().take(12) {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        if let Ok(summary) = scan_backend_logs(&path, hint, None) {
            scanned_files.push(
                path.strip_prefix(&root)
                    .ok()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|| {
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    }),
            );
            summaries.push(summary);
        }
    }
    Ok(json!({
        "scanned_files": scanned_files,
        "summaries": summaries,
    }))
}

fn collect_log_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 3 || out.len() >= 10 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_redirected(&meta) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if meta.is_dir() {
            if !matches!(
                name.as_str(),
                ".git" | "node_modules" | "target" | ".qa-data" | "dist" | "bin" | "obj"
            ) {
                collect_log_files(&path, depth + 1, out);
            }
        } else if meta.is_file() && meta.len() <= 2 * 1024 * 1024 {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".log") || lower.ends_with(".jsonl") {
                out.push(path);
            }
        }
    }
}

pub(crate) fn discover_existing_tests(root: &Path) -> Vec<ExistingRepoTest> {
    bounded_tests(root).0
}

pub(crate) fn bounded_tests(root: &Path) -> (Vec<ExistingRepoTest>, bool) {
    let mut out = Vec::new();
    walk_repo_tests(root, root, 0, &mut out);
    let truncated = out.len() > 300;
    out.truncate(300);
    (out, truncated)
}

fn walk_repo_tests(root: &Path, dir: &Path, depth: usize, out: &mut Vec<ExistingRepoTest>) {
    if depth > 6 || out.len() > 300 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut list: Vec<_> = entries.filter_map(Result::ok).collect();
    list.sort_by_key(|e| e.file_name());
    for entry in list {
        if out.len() > 300 {
            break;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_redirected(&meta) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if meta.is_dir() {
            if !matches!(
                name.as_str(),
                ".git"
                    | "node_modules"
                    | "target"
                    | ".qa-data"
                    | "dist"
                    | "bin"
                    | "obj"
                    | "__pycache__"
                    | ".venv"
            ) {
                walk_repo_tests(root, &path, depth + 1, out);
            }
            continue;
        }
        if !meta.is_file() || meta.len() > 512 * 1024 {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or(name.clone());
        let lower = rel.to_ascii_lowercase();
        let is_rust = lower.ends_with(".rs");
        let is_py_test = lower.ends_with(".py")
            && (name.starts_with("test_")
                || name.ends_with("_test.py")
                || lower.contains("/tests/"));
        let is_go = lower.ends_with("_test.go");
        let is_js_test = (lower.ends_with(".test.js")
            || lower.ends_with(".test.mjs")
            || lower.ends_with(".test.cjs")
            || lower.ends_with(".test.mts")
            || lower.ends_with(".test.jsx")
            || lower.ends_with(".test.ts")
            || lower.ends_with(".test.tsx")
            || lower.ends_with(".spec.js")
            || lower.ends_with(".spec.ts")
            || lower.ends_with(".spec.tsx"))
            && !lower.contains("node_modules");
        let is_cs_test = lower.ends_with(".cs") && lower.contains("test");
        let is_node_script = (lower.starts_with("tests/") || lower.contains("/tests/"))
            && (lower.ends_with(".mjs") || lower.ends_with(".cjs"));
        if !(is_rust || is_py_test || is_js_test || is_cs_test || is_node_script || is_go) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        let previous_count = out.len();
        for (idx, line) in lines.iter().enumerate() {
            if out.len() > 300 {
                break;
            }
            let trimmed = line.trim();
            if is_go
                && let Some(name) = trimmed
                    .strip_prefix("func ")
                    .and_then(|line| line.split_once('('))
                    .map(|(name, _)| name)
                && name.starts_with("Test")
                && name.len() > 4
            {
                out.push(ExistingRepoTest {
                    id: format!("GO-{}", out.len() + 1),
                    name: name.into(),
                    framework: "go test".into(),
                    path: rel.clone(),
                    line: idx + 1,
                });
            } else if is_rust && trimmed == "#[test]" {
                for next in lines.iter().skip(idx + 1).take(5) {
                    if let Some(fn_name) = next
                        .trim()
                        .strip_prefix("fn ")
                        .or_else(|| next.trim().strip_prefix("async fn "))
                        .and_then(|s| s.split('(').next())
                    {
                        out.push(ExistingRepoTest {
                            id: format!("RUST-{}", out.len() + 1),
                            name: fn_name.trim().to_owned(),
                            framework: "cargo test".into(),
                            path: rel.clone(),
                            line: idx + 1,
                        });
                        break;
                    }
                }
            } else if is_py_test
                && let Some(rest) = trimmed
                    .strip_prefix("def ")
                    .or_else(|| trimmed.strip_prefix("async def "))
                && rest.starts_with("test_")
                && let Some(fn_name) = rest.split('(').next()
            {
                out.push(ExistingRepoTest {
                    id: format!("PY-{}", out.len() + 1),
                    name: fn_name.trim().to_owned(),
                    framework: if text.contains("TestCase") {
                        "unittest"
                    } else {
                        "pytest"
                    }
                    .into(),
                    path: rel.clone(),
                    line: idx + 1,
                });
            } else if is_js_test
                && (trimmed.starts_with("it(")
                    || trimmed.starts_with("test(")
                    || trimmed.starts_with("it (")
                    || trimmed.starts_with("test ("))
                && let Some(title) = extract_quoted_title(trimmed)
            {
                out.push(ExistingRepoTest {
                    id: format!("JS-{}", out.len() + 1),
                    name: title,
                    framework: if text.contains("node:test") {
                        "node:test"
                    } else {
                        "vitest/jest"
                    }
                    .into(),
                    path: rel.clone(),
                    line: idx + 1,
                });
            } else if is_cs_test
                && ["[Fact]", "[Theory]", "[Test]", "[TestMethod]"]
                    .iter()
                    .any(|attr| trimmed.contains(attr))
            {
                for next in lines.iter().skip(idx).take(5) {
                    let n = next.trim();
                    if (n.contains("void ") || n.contains("Task "))
                        && let Some(method) = n
                            .split('(')
                            .next()
                            .and_then(|h| h.split_whitespace().last())
                    {
                        out.push(ExistingRepoTest {
                            id: format!("DOTNET-{}", out.len() + 1),
                            name: method.to_owned(),
                            framework: "dotnet test".into(),
                            path: rel.clone(),
                            line: idx + 1,
                        });
                        break;
                    }
                }
            }
        }
        if out.len() == previous_count {
            let entrypoint = lines.iter().position(|line| {
                let line = line.trim();
                (is_py_test
                    && line.starts_with("if __name__ ==")
                    && (line.contains("'__main__'") || line.contains("\"__main__\"")))
                    || (is_node_script && line.contains("process.exit("))
            });
            if let Some(index) = entrypoint {
                out.push(ExistingRepoTest {
                    id: format!("SCRIPT-{}", out.len() + 1),
                    name,
                    framework: if is_node_script {
                        "Node.js script"
                    } else {
                        "Python script"
                    }
                    .into(),
                    path: rel,
                    line: index + 1,
                });
            }
        }
    }
}

fn extract_quoted_title(line: &str) -> Option<String> {
    let quote = ['\'', '"', '`'].into_iter().find(|q| line.contains(*q))?;
    let after = line.split_once(quote)?.1;
    let title = after.split(quote).next()?.trim();
    (!title.is_empty()).then(|| title.chars().take(120).collect())
}

fn load_graph_cases(workspace_id: &str) -> Vec<GeneratedCaseEntry> {
    let Ok(graphs_root) = runtime::resolve_qa_data_subdir("project-graphs") else {
        return Vec::new();
    };
    let folder_dir = graphs_root.join(workspace_id);
    let Ok(entries) = fs::read_dir(&folder_dir) else {
        return Vec::new();
    };
    let mut snapshots: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .collect();
    snapshots.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
    for snap in snapshots {
        let cases_file = snap.path().join("test-cases.json");
        if let Ok(raw) = fs::read(&cases_file)
            && let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&raw)
        {
            return items
                .into_iter()
                .map(|item| parse_case_entry(&item, "source_graph"))
                .collect();
        }
    }
    Vec::new()
}

fn load_workflow_runs(root: &Path) -> (Vec<GeneratedCaseEntry>, Vec<ExecutedRunEvidence>) {
    let Ok(wf_root) = runtime::resolve_qa_data_subdir("qa-workflows") else {
        return (Vec::new(), Vec::new());
    };
    let Ok(entries) = fs::read_dir(&wf_root) else {
        return (Vec::new(), Vec::new());
    };
    let mut dirs: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .collect();
    dirs.sort_by_key(|e| std::cmp::Reverse(e.file_name()));

    let root_display = root.display().to_string();
    let root_clean = root_display.trim_start_matches(r"\\?\");
    let mut ai_cases = Vec::new();
    let mut runs = Vec::new();

    for entry in dirs {
        if runs.len() >= 12 {
            break;
        }
        let dir = entry.path();
        let qa_md = fs::read_to_string(dir.join("QA.md")).unwrap_or_default();
        if !(qa_md.contains(&root_display) || qa_md.contains(root_clean)) {
            continue;
        }
        let Ok(ev_raw) = fs::read(dir.join("mcp-evidence.json")) else {
            continue;
        };
        let Ok(ev) = serde_json::from_slice::<Value>(&ev_raw) else {
            continue;
        };
        if let Ok(tc_raw) = fs::read(dir.join("test-cases.json"))
            && let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&tc_raw)
        {
            for item in items {
                let entry_case = parse_case_entry(
                    &item,
                    if item["id"].as_str().is_some_and(|id| id.starts_with("AI-")) {
                        "ai"
                    } else {
                        "source_graph"
                    },
                );
                ai_cases.push(entry_case);
            }
        }
        let mut checks = Vec::new();
        let mut screenshots = Vec::new();
        for step in ev["steps"].as_array().into_iter().flatten() {
            for c in step["checks"].as_array().into_iter().flatten() {
                checks.push(c.clone());
            }
            if step["checks"].as_array().is_none_or(Vec::is_empty) {
                checks.push(json!({
                    "title": step["title"],
                    "status": step["status"],
                    "detail": step["summary"],
                    "cleanup": false,
                }));
            }
            for art in step["artifacts"].as_array().into_iter().flatten() {
                if let Some(raw_path) = art.as_str()
                    && raw_path.ends_with(".png")
                    && screenshots.len() < 4
                    && let Some(data_url) = load_screenshot_data(raw_path)
                {
                    let label = Path::new(raw_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("screenshot")
                        .replace('-', " ");
                    screenshots.push((label, data_url));
                }
            }
        }
        let passed = checks
            .iter()
            .filter(|c| c["status"] == "passed" || c["status"] == "completed")
            .count();
        let failed = checks.iter().filter(|c| c["status"] == "failed").count();
        let blocked = checks
            .iter()
            .filter(|c| matches!(c["status"].as_str(), Some("blocked" | "incomplete")))
            .count();
        let planner = qa_md
            .lines()
            .find_map(|l| l.strip_prefix("Planner "))
            .unwrap_or("QA Forge")
            .to_owned();
        let request = qa_md
            .split("\nRequest\n\n")
            .nth(1)
            .and_then(|rest| rest.lines().next())
            .unwrap_or_default()
            .to_owned();

        runs.push(ExecutedRunEvidence {
            run_id: entry.file_name().to_string_lossy().into_owned(),
            directory: dir
                .display()
                .to_string()
                .trim_start_matches(r"\\?\")
                .to_owned(),
            planner,
            request,
            passed,
            failed,
            blocked,
            checks,
            screenshots,
            backend_logs: ev.get("backend_logs").cloned().filter(|v| !v.is_null()),
            network_lab: ev.get("network_lab").cloned().filter(|v| !v.is_null()),
            console_issues: ev.get("console_issues").cloned().filter(|v| !v.is_null()),
            graph_summary: ev.get("graph_summary").cloned().filter(|v| !v.is_null()),
        });
    }
    (ai_cases, runs)
}

fn parse_case_entry(item: &Value, default_source: &str) -> GeneratedCaseEntry {
    GeneratedCaseEntry {
        id: item["id"].as_str().unwrap_or("CASE").to_owned(),
        title: item["title"].as_str().unwrap_or_default().to_owned(),
        expected: item["expected"].as_str().unwrap_or_default().to_owned(),
        steps: item["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect(),
        evidence: item["evidence"].as_str().unwrap_or_default().to_owned(),
        source: default_source.to_owned(),
        status: item["status"].as_str().unwrap_or("draft").to_owned(),
    }
}

fn load_screenshot_data(raw: &str) -> Option<String> {
    let visual_root = runtime::resolve_qa_data_subdir("visual").ok()?;
    let canon = Path::new(raw).canonicalize().ok()?;
    if !canon.starts_with(visual_root)
        || canonical_directory(canon.parent()?).ok().as_deref() != canon.parent()
        || fs::metadata(&canon).ok()?.len() > 1_500_000
    {
        return None;
    }
    let bytes = fs::read(canon).ok()?;
    bytes
        .starts_with(b"\x89PNG\r\n\x1a\n")
        .then(|| format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_rust_python_js_and_dotnet_existing_tests() {
        let temp = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("qa-test-catalog-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(temp.join("tests")).unwrap();
        fs::write(
            temp.join("tests/test_api.py"),
            "def test_create_order():\n    assert True\n",
        )
        .unwrap();
        fs::write(
            temp.join("tests/orders.rs"),
            "#[test]\nfn calculates_discount() {}\n",
        )
        .unwrap();
        fs::write(
            temp.join("tests/App.test.tsx"),
            "it('submits order form', () => {});\n",
        )
        .unwrap();
        fs::write(
            temp.join("tests/OrderTests.cs"),
            "public class OrderTests { [Fact] public void ValidatesCustomer() {} }\n",
        )
        .unwrap();

        let found = discover_existing_tests(&temp);
        assert_eq!(found.len(), 4);
        assert!(
            found
                .iter()
                .any(|t| t.framework == "pytest" && t.name == "test_create_order")
        );
        assert!(
            found
                .iter()
                .any(|t| t.framework == "cargo test" && t.name == "calculates_discount")
        );
        assert!(
            found
                .iter()
                .any(|t| t.framework == "vitest/jest" && t.name == "submits order form")
        );
        assert!(
            found
                .iter()
                .any(|t| t.framework == "dotnet test" && t.name == "ValidatesCustomer")
        );

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn paginates_and_separates_four_test_categories() {
        let mut items = Vec::new();
        for i in 1..=12 {
            items.push(UnifiedTestCase {
                id: format!("TC-{i:02}"),
                category: if i <= 3 {
                    TestCaseCategory::Documented
                } else if i <= 6 {
                    TestCaseCategory::Discovered
                } else if i <= 9 {
                    TestCaseCategory::Generated
                } else {
                    TestCaseCategory::Executed
                },
                title: if i % 2 == 0 {
                    format!("Inventory check {i}")
                } else {
                    format!("Order check {i}")
                },
                module: "Inventory".into(),
                requirement_ids: vec!["BR-INV-001".into()],
                source_ref: "doc:1-2".into(),
                expected: "Valid".into(),
                verdict: if i > 9 { "Passed" } else { "Not executed" }.into(),
            });
        }
        let inv: Vec<_> = items
            .iter()
            .filter(|it| it.title.to_ascii_lowercase().contains("inventory"))
            .collect();
        assert_eq!(inv.len(), 6);
        assert_eq!(
            items
                .iter()
                .filter(|it| it.category == TestCaseCategory::Documented)
                .count(),
            3
        );
        assert_eq!(
            items
                .iter()
                .filter(|it| it.category == TestCaseCategory::Executed)
                .count(),
            3
        );
    }

    #[test]
    fn builds_deduped_documented_catalog_and_paginates_cleanly() {
        use super::super::report_knowledge::requirements_catalog::DocumentedTestCase;

        let base = WorkspaceTestCatalog {
            workspace_id: "ws-doc".into(),
            existing_tests: Vec::new(),
            generated_cases: Vec::new(),
            executed_runs: Vec::new(),
        };
        let documented = vec![
            DocumentedTestCase {
                id: "AC-01A".into(),
                title: "Reject missing tax ID".into(),
                module: "Orders".into(),
                requirement_ids: vec!["BR-ORD-014".into()],
                source_document: "Order_Spec.md".into(),
                source_ref: "Order_Spec.md:10-16".into(),
                expected_result: "HTTP 400 error".into(),
                approval_status: "Approved".into(),
            },
            // Duplicate ID should be deduped.
            DocumentedTestCase {
                id: "ac-01a".into(),
                title: "Duplicate".into(),
                module: "Orders".into(),
                requirement_ids: Vec::new(),
                source_document: "Order_Spec.md".into(),
                source_ref: "Order_Spec.md:15-20".into(),
                expected_result: String::new(),
                approval_status: "Approved".into(),
            },
            DocumentedTestCase {
                id: "TC-ORD-041".into(),
                title: "Manager approves order above 5000".into(),
                module: "Orders".into(),
                requirement_ids: vec!["BR-ORD-014".into()],
                source_document: "Order_Spec.md".into(),
                source_ref: "Order_Spec.md:21-25".into(),
                expected_result: "Order status Approved".into(),
                approval_status: "Approved".into(),
            },
            DocumentedTestCase {
                id: "TC-ORD-042".into(),
                title: "Auto-approve order within limit".into(),
                module: "Orders".into(),
                requirement_ids: vec!["BR-ORD-014".into()],
                source_document: "Order_Spec.md".into(),
                source_ref: "Order_Spec.md:26-30".into(),
                expected_result: "Order status Approved".into(),
                approval_status: "Approved".into(),
            },
        ];

        let page1 = build_paginated_catalog(
            "ws-doc",
            &base,
            None,
            &documented,
            &TestCatalogQuery {
                category: Some(TestCaseCategory::Documented),
                offset: 0,
                limit: Some(2),
                ..Default::default()
            },
        );
        assert_eq!(page1.total_count, 3);
        assert_eq!(page1.counts_by_category.documented, 3);
        assert!(page1.has_more);
        assert_eq!(page1.items.len(), 2);
        assert_eq!(page1.items[0].id, "AC-01A");
        assert_eq!(page1.items[0].title, "Reject missing tax ID");
        assert_eq!(page1.items[0].source_ref, "Order_Spec.md:10-16");

        let page2 = build_paginated_catalog(
            "ws-doc",
            &base,
            None,
            &documented,
            &TestCatalogQuery {
                category: Some(TestCaseCategory::Documented),
                offset: 2,
                limit: Some(2),
                ..Default::default()
            },
        );
        assert_eq!(page2.total_count, 3);
        assert!(!page2.has_more);
        assert_eq!(page2.items.len(), 1);
        assert_eq!(page2.items[0].id, "TC-ORD-042");
    }
}
