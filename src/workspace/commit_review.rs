//! QA review of an immutable Git comparison. Runtime evidence has its own scope.
use super::report_knowledge::{self, ReportHit};
use crate::{
    gitops::{func_diff, trajectory, types::GitOid},
    run_progress::RunProgress,
    source_graph::knowledge,
};
use serde::{Deserialize, Serialize};
use std::{
    fmt::Write,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_REVIEW: AtomicU64 = AtomicU64::new(0);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitReviewRequest {
    pub workspace_id: String,
    pub base: String,
    pub head: String,
    pub report_query: Option<String>,
    #[serde(default)]
    pub gemini: bool,
    #[serde(default)]
    pub run_candidate: bool,
    #[serde(default)]
    pub run_checkout_reference: bool,
}

#[derive(Serialize)]
pub struct CandidateCase {
    id: String,
    kind: &'static str,
    subject: String,
    procedure: String,
    expected: String,
    requirement_evidence: Option<String>,
    status: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImpactRow {
    pub change: String,
    pub related_requirement: String,
    pub risk: &'static str,
    pub recommended_tests: String,
    pub affected_surfaces: Vec<String>,
}

#[derive(Serialize)]
pub struct CommitReview {
    pub base_oid: String,
    pub head_oid: String,
    pub verdict: &'static str,
    pub directory: String,
    pub markdown: String,
    pub cases: Vec<CandidateCase>,
    pub incomplete_analysis: bool,
    pub incomplete_reasons: Vec<String>,
    pub impact_rows: Vec<ImpactRow>,
}

pub fn review(
    request: CommitReviewRequest,
    progress: &RunProgress,
) -> Result<CommitReview, String> {
    progress.phase("Pinning Git revisions and reviewing the diff")?;
    let root = super::resolve_registered(&request.workspace_id)?;
    let diff = func_diff::compare_repo_functions(&root, &request.base, &request.head)?;
    let commits = trajectory::commits_in_comparison(&root, &diff.base_oid, &diff.head_oid)?;
    let head_oid = GitOid::parse(&diff.head_oid)?;
    let base_oid = GitOid::parse(&diff.base_oid)?;
    let head = knowledge::snapshot(&root, &head_oid)?;
    let base = if head_oid == base_oid {
        head.clone()
    } else {
        knowledge::snapshot(&root, &base_oid)?
    };
    let impact = crate::blast_radius::plan(&diff, &base, &head, &[], &[]);

    progress.phase("Checking requirements, user stories and test coverage")?;
    let supplied_query = request
        .report_query
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let local_query = commits
        .iter()
        .filter(|commit| commit.side == "head")
        .take(4)
        .map(|commit| commit.subject.as_str())
        .chain(diff.entries.iter().take(8).map(|entry| entry.name.as_str()))
        .chain(
            impact
                .l4_business
                .iter()
                .take(6)
                .map(|rule| rule.label.as_str()),
        )
        .chain(["business analysis user stories acceptance criteria"])
        .collect::<Vec<_>>()
        .join(" ");
    let query: String = supplied_query
        .unwrap_or(&local_query)
        .chars()
        .take(900)
        .collect();
    // Only text explicitly entered by the operator is eligible for cloud embedding.
    let semantic = request.gemini && supplied_query.is_some();
    let (reports, retrieval_note) = match report_knowledge::search_with_progress(
        &request.workspace_id,
        &query,
        semantic,
        progress,
    ) {
        Ok(hits) => (hits, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    progress.check()?;
    let impacted_rules: Vec<_> = head
        .rules
        .values()
        .filter(|rule| {
            impact
                .l4_business
                .iter()
                .any(|finding| finding.label == rule.id)
        })
        .collect();
    let mut authorities: std::collections::BTreeMap<&str, Vec<&str>> =
        std::collections::BTreeMap::new();
    for finding in &impact.l4_business {
        let Some(rule) = head.rules.get(&finding.label) else {
            continue;
        };
        let Some(path) = finding.path.as_deref() else {
            continue;
        };
        if finding.commit == head.commit && rule.approved && !head.stale_rules.contains(&rule.id) {
            authorities
                .entry(path)
                .or_default()
                .push(rule.locator.as_str());
        }
    }
    for locators in authorities.values_mut() {
        locators.sort_unstable();
        locators.dedup();
    }
    let catalog =
        report_knowledge::requirements_catalog::extract_requirements_catalog(&request.workspace_id)
            .ok();
    let (cases, impact_rows, planning_warnings) =
        plan_cases_with_impact_detailed(&diff, &impact, &authorities, catalog.as_ref(), progress)?;

    let mut incomplete_reasons = Vec::new();
    if diff.truncated {
        incomplete_reasons.push(format!(
            "Git diff reached file limit ({} paths analyzed; additional files truncated).",
            diff.changed_paths.len()
        ));
    }
    if !diff.skipped_files.is_empty() {
        let shown: Vec<_> = diff.skipped_files.iter().take(5).cloned().collect();
        let extra = diff.skipped_files.len().saturating_sub(shown.len());
        let suffix = if extra > 0 {
            format!(" (+{extra} more)")
        } else {
            String::new()
        };
        incomplete_reasons.push(format!(
            "{} file(s) were skipped during AST diff: {}{}",
            diff.skipped_files.len(),
            shown.join(", "),
            suffix
        ));
    }
    if !impact.unknowns.is_empty() {
        incomplete_reasons.push(format!(
            "{} coverage/dependency unknown(s) reported by blast-radius graph.",
            impact.unknowns.len()
        ));
    }
    if let Some(ref error) = retrieval_note {
        incomplete_reasons.push(format!(
            "Report knowledge retrieval unavailable: {}",
            one_line(error)
        ));
    }
    incomplete_reasons.extend(planning_warnings);
    let incomplete_analysis = !incomplete_reasons.is_empty();

    let mut candidate_error = None;
    let candidate = if request.run_candidate || request.run_checkout_reference {
        progress.phase("Verifying approved checkout package identity")?;
        match crate::checkout::verification_package(&root, &head_oid) {
            Ok(result) => result,
            Err(error) => {
                candidate_error = Some(error);
                None
            }
        }
    } else {
        None
    };
    let verdict = match &candidate {
        Some(package)
            if package.unit_checks.baseline_wrong_outputs == 0
                && package.unit_checks.smoke_cases_total > 0
                && package.unit_checks.smoke_cases_passed
                    == package.unit_checks.smoke_cases_total
                && package.runtime.verdict == crate::rules::Verdict::Verified =>
        {
            "verified_synthetic_candidate"
        }
        Some(_) => "failed_synthetic_candidate",
        None => "unable_to_verify",
    };

    let mut markdown = String::from("# Commit QA report\n\n");
    let _ = writeln!(
        markdown,
        "- Base `{}`\n- Candidate `{}`\n- Verdict **{}**",
        diff.base_oid,
        diff.head_oid,
        verdict.replace('_', " ")
    );
    markdown.push_str("\n## Git diff and possible issues\n\n");
    let _ = writeln!(
        markdown,
        "{} changed files, {} function changes, and {} static JSX/TSX button changes.",
        diff.changed_paths.len(),
        diff.entries.len(),
        diff.buttons.changes.len()
    );
    for path in &diff.changed_paths {
        let _ = writeln!(markdown, "- Changed path `{}`", one_line(path));
    }
    if !impact_rows.is_empty() {
        markdown.push_str(
            "\n| Change | Related requirement | Risk | Recommended tests |\n|---|---|---|---|\n",
        );
        for row in &impact_rows {
            let _ = writeln!(
                markdown,
                "| {} | {} | {} | {} |",
                one_line(&row.change),
                one_line(&row.related_requirement),
                row.risk,
                one_line(&row.recommended_tests)
            );
        }
        markdown.push('\n');
    }
    let head_commits: Vec<_> = commits
        .iter()
        .filter(|commit| commit.side == "head")
        .collect();
    for commit in head_commits.iter().take(12) {
        let _ = writeln!(markdown, "- `{}` {}", commit.oid, one_line(&commit.subject));
    }
    if head_commits.len() > 12 {
        let _ = writeln!(
            markdown,
            "- Partial display: showing 12 of {} candidate commits (display limit 12).",
            head_commits.len()
        );
    }
    if let Some(message) = commit_message(&root, &head_oid) {
        let _ = writeln!(
            markdown,
            "\nCandidate commit message\n\n> {}\n",
            one_line(&message)
        );
    }
    let filtered_entries: Vec<_> = diff
        .entries
        .iter()
        .filter(|entry| candidate.is_none() || entry.path != "checkout.js")
        .collect();
    for change in filtered_entries.iter().take(12) {
        let _ = writeln!(
            markdown,
            "- Function `{}` in `{}` · {:?}",
            one_line(&change.name),
            one_line(&change.path),
            change.change_kind
        );
    }
    if filtered_entries.len() > 12 {
        let _ = writeln!(
            markdown,
            "- Partial display: showing 12 of {} function changes in summary (all paths mapped in impact table and test cases; display limit 12).",
            filtered_entries.len()
        );
    }
    for change in diff.buttons.changes.iter().take(8) {
        if let Some(button) = change.after.as_ref().or(change.before.as_ref()) {
            let _ = writeln!(
                markdown,
                "- Static button {} · {} at `{}:{}`",
                change.change,
                one_line(&button.name),
                one_line(&button.path),
                button.line
            );
        }
    }
    if diff.buttons.changes.len() > 8 {
        let _ = writeln!(
            markdown,
            "- Partial display: showing 8 of {} static button changes (display limit 8).",
            diff.buttons.changes.len()
        );
    }
    let _ = writeln!(markdown, "- Regression scope · {:?}", impact.decision);
    let surfaces: Vec<_> = impact
        .l2_dependencies
        .iter()
        .chain(&impact.l3_system)
        .collect();
    for finding in surfaces.iter().take(8) {
        let _ = writeln!(
            markdown,
            "- Affected dependency or system surface · {} · {}",
            one_line(&finding.label),
            one_line(finding.path.as_deref().unwrap_or(&finding.source))
        );
    }
    if surfaces.len() > 8 {
        let _ = writeln!(
            markdown,
            "- Partial display: showing 8 of {} affected dependency/system surfaces (display limit 8).",
            surfaces.len()
        );
    }
    for gap in impact.unknowns.iter().take(12) {
        let _ = writeln!(markdown, "- Coverage gap · {}", one_line(&gap.reason));
    }
    if impact.unknowns.len() > 12 {
        let _ = writeln!(
            markdown,
            "- Partial display: showing 12 of {} coverage gaps (display limit 12).",
            impact.unknowns.len()
        );
    }
    if incomplete_analysis {
        markdown.push_str("- **Incomplete analysis**:\n");
        for reason in &incomplete_reasons {
            let _ = writeln!(markdown, "  - {}", one_line(reason));
        }
    }
    markdown.push_str("\n## Business requirements and report evidence\n\n");
    if reports.is_empty() {
        markdown.push_str("- No matching BA or story passages were retrieved. Import the relevant requirements or enter a more specific report query.\n");
    }
    if let Some(error) = retrieval_note {
        let _ = writeln!(
            markdown,
            "- Report retrieval unavailable · {}",
            one_line(&error)
        );
    }
    for hit in &reports {
        write_citation(&mut markdown, hit);
    }
    if impacted_rules.is_empty() {
        markdown.push_str(
            "- The pinned graph has no approved business mapping for the identified changes.\n",
        );
    }
    for (kind, label) in [
        ("business_analysis", "BA report"),
        ("user_stories", "user story"),
    ] {
        if !reports.iter().any(|hit| hit.kind == kind) {
            let _ = writeln!(
                markdown,
                "- No matching {label} passage was found for this scope."
            );
        }
    }
    let incomplete = diff
        .changed_paths
        .iter()
        .filter(|path| !authorities.contains_key(path.as_str()))
        .count();
    let _ = writeln!(
        markdown,
        "- Current approved rule mappings cover {} of {} changed paths. Review the remaining paths for missing or stale acceptance criteria.",
        diff.changed_paths.len() - incomplete,
        diff.changed_paths.len()
    );
    for rule in impacted_rules.iter().take(12) {
        let state = if rule.approved && !head.stale_rules.contains(&rule.id) {
            "current approval"
        } else {
            "missing or stale approval"
        };
        let _ = writeln!(
            markdown,
            "- Rule `{}` · story `{}` · {} · {}",
            one_line(&rule.id),
            one_line(&rule.story),
            state,
            one_line(&rule.locator)
        );
        if let Some(issue) = &rule.jira {
            let _ = writeln!(markdown, "  - Linked issue `{}`", one_line(issue));
        }
    }
    if impacted_rules.len() > 12 {
        let _ = writeln!(
            markdown,
            "- Partial display: showing 12 of {} impacted rules (display limit 12).",
            impacted_rules.len()
        );
    }
    markdown.push_str("\n## Test coverage and draft cases\n\n");
    for decision in impact.l5_tests.iter().take(12) {
        let _ = writeln!(
            markdown,
            "- Existing case `{}` · {:?} · {}",
            one_line(&decision.case_id),
            decision.disposition,
            one_line(&decision.reason)
        );
    }
    if impact.l5_tests.len() > 12 {
        let _ = writeln!(
            markdown,
            "- Partial display: showing 12 of {} existing mapped test cases (display limit 12).",
            impact.l5_tests.len()
        );
    }
    if impact.l5_tests.is_empty() {
        markdown.push_str(
            "- The pinned graph did not identify any mapped test cases for this comparison.\n",
        );
    }
    for case in &cases {
        let _ = writeln!(
            markdown,
            "- **{} · {}** · {}. {} Expected result: {}",
            case.id, case.kind, case.subject, case.procedure, case.expected
        );
    }
    markdown.push_str("\n## Candidate execution\n\n");
    if let Some(package) = &candidate {
        let _ = writeln!(
            markdown,
            "The candidate tree matched the approved synthetic checkout source, requirements, and bundle. The observed artifact hash was `{}`. The pinned test-plan draft is in `checkout-plan.json`.\n",
            package.runtime.artifact_sha256
        );
        write_fixture_results(&mut markdown, &package.unit_checks, Some(&package.runtime));
    } else {
        markdown.push_str("| Check | Evidence required | Result |\n| --- | --- | --- |\n");
        markdown.push_str("| Unit | Results from an approved runner for the pinned candidate build | Blocked |\n| Smoke | Launch and expected behavior of that build on an approved target | Blocked |\n| Business logic | Current approved rule, independent oracle, and candidate observations | Blocked |\n");
        markdown.push_str("\nThis review has no approved runner or artifact receipt bound to the candidate commit.\n");
    }
    if let Some(error) = &candidate_error {
        let _ = writeln!(
            markdown,
            "- Candidate checkout check unavailable · {}",
            one_line(error)
        );
    }
    if request.run_checkout_reference && verdict == "unable_to_verify" && candidate_error.is_none()
    {
        progress.phase("Running the approved synthetic checkout reference")?;
        let validation = crate::checkout::evaluate();
        markdown.push_str("\n## Bundled checkout reference\n\n");
        progress.check()?;
        let runtime = crate::checkout::live_verify();
        write_fixture_results(&mut markdown, &validation, runtime.as_ref().ok());
        if let Err(error) = runtime {
            let _ = writeln!(
                markdown,
                "- Live Chrome reference unavailable · {}",
                one_line(&error)
            );
        }
        markdown.push_str("\nThese results identify the bundled checkout reference artifact. Candidate verification remains blocked.\n");
    }
    progress.phase("Saving the commit QA report")?;
    let dir = review_dir(&request.workspace_id)?;
    let review = CommitReview {
        base_oid: diff.base_oid,
        head_oid: diff.head_oid,
        verdict,
        directory: dir.to_string_lossy().into_owned(),
        markdown,
        cases,
        incomplete_analysis,
        incomplete_reasons,
        impact_rows,
    };
    let json = |value: serde_json::Value| {
        serde_json::to_vec_pretty(&value).map_err(|error| error.to_string())
    };
    if let Some(package) = &candidate {
        crate::cli::write_atomic_bytes(
            &dir.join("checkout-plan.json"),
            &json(serde_json::json!(package.draft))?,
        )?;
    }
    crate::cli::write_atomic_bytes(
        &dir.join("test-cases.json"),
        &json(serde_json::json!(review.cases))?,
    )?;
    crate::cli::write_atomic_bytes(
        &dir.join("report-citations.json"),
        &json(serde_json::json!(reports))?,
    )?;
    crate::cli::write_atomic_bytes(&dir.join("QA.md"), review.markdown.as_bytes())?;
    Ok(review)
}

fn write_fixture_results(
    output: &mut String,
    unit: &crate::checkout::EvaluationReport,
    runtime: Option<&crate::checkout::CheckoutEvidence>,
) {
    let _ = writeln!(
        output,
        "- Pricing checks passed {}/{}.\n- Smoke cases passed {}/{}.\n- The independent oracle detected {}/{} seeded faults.",
        unit.corpus_size - unit.baseline_wrong_outputs,
        unit.corpus_size,
        unit.smoke_cases_passed,
        unit.smoke_cases_total,
        unit.killed_mutants,
        unit.effective_denominator
    );
    if let Some(evidence) = runtime {
        let _ = writeln!(
            output,
            "- Live Chrome checkout and UI/HTTP/SQLite oracle · {:?}. Expected total {}. Observed totals {}, {}, {}. Evidence directory `{}`.",
            evidence.verdict,
            evidence.expected_total_minor,
            evidence.observed_ui_total_minor,
            evidence.observed_http_total_minor,
            evidence.observed_sqlite_total_minor,
            one_line(&evidence.evidence_directory)
        );
    }
}

fn classify_surface_layers(path: &str, has_buttons: bool) -> Vec<&'static str> {
    let lower = path.to_ascii_lowercase();
    let mut layers = Vec::new();
    if lower.contains("migration")
        || lower.ends_with(".sql")
        || lower.contains("schema")
        || lower.contains("model")
        || lower.contains("entity")
        || lower.contains("repository")
    {
        layers.push("database_migration");
    }
    if lower.contains("api")
        || lower.contains("controller")
        || lower.contains("route")
        || lower.contains("handler")
        || lower.contains("endpoint")
        || lower.contains("openapi")
        || lower.contains("graphql")
    {
        layers.push("api_contract");
    }
    if has_buttons
        || lower.ends_with(".tsx")
        || lower.ends_with(".jsx")
        || lower.ends_with(".vue")
        || lower.ends_with(".svelte")
        || lower.ends_with(".xaml")
        || lower.contains("form")
        || lower.contains("view")
        || lower.contains("screen")
    {
        layers.push("ui_screen_or_form");
    }
    if lower.contains("auth")
        || lower.contains("role")
        || lower.contains("permission")
        || lower.contains("security")
    {
        layers.push("security_role");
    }
    if lower.contains("calc")
        || lower.contains("price")
        || lower.contains("discount")
        || lower.contains("tax")
        || lower.contains("order")
        || lower.contains("inventory")
        || lower.contains("stock")
        || lower.contains("payment")
        || lower.contains("service")
    {
        layers.push("business_logic");
    }
    if layers.is_empty() {
        layers.push("application_module");
    }
    layers
}

fn risk_for_layers(layers: &[&str], path: &str, has_req: bool) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if layers.contains(&"security_role")
        || layers.contains(&"database_migration")
        || lower.contains("inventory")
        || lower.contains("stock")
        || lower.contains("payment")
    {
        "Critical"
    } else if layers.contains(&"business_logic") || layers.contains(&"api_contract") || has_req {
        "High"
    } else {
        "Medium"
    }
}

const MAX_MATCHED_REQS_PER_PATH: usize = 12;
const MAX_BRAIN_CASES_PER_REQ: usize = 4;

fn is_generic_path_term(term: &str) -> bool {
    matches!(
        term,
        "src"
            | "lib"
            | "app"
            | "mod"
            | "tsx"
            | "jsx"
            | "vue"
            | "sql"
            | "json"
            | "yaml"
            | "yml"
            | "toml"
            | "test"
            | "tests"
            | "spec"
            | "index"
            | "main"
            | "util"
            | "utils"
            | "helper"
            | "helpers"
            | "common"
            | "shared"
            | "types"
            | "type"
            | "file"
            | "files"
            | "code"
            | "page"
            | "pages"
            | "view"
            | "views"
            | "form"
            | "forms"
            | "component"
            | "components"
            | "service"
            | "services"
            | "controller"
            | "controllers"
            | "route"
            | "routes"
            | "handler"
            | "handlers"
            | "module"
            | "modules"
    )
}

fn tokenize_lower(text: &str) -> std::collections::BTreeSet<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 3)
        .map(str::to_string)
        .collect()
}

fn match_requirements_for_path<'a>(
    path: &str,
    functions: &[String],
    callers: &[String],
    sys_surfaces: &[String],
    catalog: &'a report_knowledge::requirements_catalog::RequirementCatalog,
) -> (
    Vec<&'a report_knowledge::requirements_catalog::RequirementRecord>,
    Option<String>,
) {
    let mut path_terms: Vec<String> = path
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 3 && !is_generic_path_term(t))
        .map(str::to_string)
        .collect();
    if path_terms.is_empty()
        && let Some(stem) = std::path::Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
    {
        path_terms = stem
            .to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|t| t.len() >= 3)
            .map(str::to_string)
            .collect();
    }
    path_terms.sort();
    path_terms.dedup();

    let fn_terms: Vec<String> = functions
        .iter()
        .map(|f| f.to_ascii_lowercase())
        .filter(|f| f.len() >= 3)
        .collect();
    let mut surface_terms: Vec<String> = callers
        .iter()
        .chain(sys_surfaces.iter())
        .flat_map(|s| tokenize_lower(s))
        .filter(|t| !is_generic_path_term(t))
        .collect();
    surface_terms.sort();
    surface_terms.dedup();

    let mut scored: Vec<(
        usize,
        &'a report_knowledge::requirements_catalog::RequirementRecord,
    )> = catalog
        .records
        .iter()
        .filter_map(|r| {
            let hay = format!(
                "{} {} {} {} {}",
                r.requirement_id, r.module, r.section, r.business_condition, r.expected_result
            )
            .to_ascii_lowercase();
            let tokens = tokenize_lower(&hay);
            let mut score = 0usize;
            for f in &fn_terms {
                if tokens.contains(f) {
                    score += 10;
                } else if f.len() >= 5 && hay.contains(f.as_str()) {
                    score += 6;
                }
            }
            for t in &path_terms {
                if tokens.contains(t) {
                    score += 5;
                } else if t.len() >= 5 && hay.contains(t.as_str()) {
                    score += 2;
                }
            }
            for s in &surface_terms {
                if tokens.contains(s) {
                    score += 3;
                }
            }
            (score > 0).then_some((score, r))
        })
        .collect();

    scored.sort_by(|(score_a, a), (score_b, b)| {
        score_b
            .cmp(score_a)
            .then_with(|| a.requirement_id.cmp(&b.requirement_id))
            .then_with(|| a.source_ref.cmp(&b.source_ref))
    });

    let total_matched = scored.len();
    let warning = (total_matched > MAX_MATCHED_REQS_PER_PATH).then(|| {
        format!(
            "Path `{}` matched {} requirements; capped at {} for case generation.",
            one_line(path),
            total_matched,
            MAX_MATCHED_REQS_PER_PATH
        )
    });
    let matched = scored
        .into_iter()
        .take(MAX_MATCHED_REQS_PER_PATH)
        .map(|(_, r)| r)
        .collect();
    (matched, warning)
}

fn layer_action_guidance(layers: &[&str]) -> &'static str {
    if layers.contains(&"security_role") {
        "verify authorized and denied role boundaries, session/permission checks, and fail-closed responses"
    } else if layers.contains(&"database_migration") {
        "verify forward/rollback schema state, constraints, and persisted record integrity"
    } else if layers.contains(&"api_contract") {
        "verify request validation, response payload schema, HTTP status codes, and error paths"
    } else if layers.contains(&"ui_screen_or_form") {
        "verify component render, control interactions, validation messages, and resulting state"
    } else if layers.contains(&"business_logic") {
        "verify boundary inputs, calculation/state transitions, and independent oracle assertions"
    } else {
        "verify module entrypoints, edge inputs, and side-effect invariants"
    }
}

#[cfg(test)]
fn plan_cases_with_impact(
    diff: &func_diff::FunctionDiffReport,
    impact: &crate::blast_radius::BlastRadiusReport,
    authorities: &std::collections::BTreeMap<&str, Vec<&str>>,
    catalog: Option<&report_knowledge::requirements_catalog::RequirementCatalog>,
    progress: &RunProgress,
) -> Result<(Vec<CandidateCase>, Vec<ImpactRow>), String> {
    let (cases, rows, _) =
        plan_cases_with_impact_detailed(diff, impact, authorities, catalog, progress)?;
    Ok((cases, rows))
}

type ImpactPlan = (Vec<CandidateCase>, Vec<ImpactRow>, Vec<String>);

fn plan_cases_with_impact_detailed(
    diff: &func_diff::FunctionDiffReport,
    impact: &crate::blast_radius::BlastRadiusReport,
    authorities: &std::collections::BTreeMap<&str, Vec<&str>>,
    catalog: Option<&report_knowledge::requirements_catalog::RequirementCatalog>,
    progress: &RunProgress,
) -> Result<ImpactPlan, String> {
    let mut all_paths = Vec::with_capacity(diff.changed_paths.len());
    let mut seen_paths = std::collections::BTreeSet::new();
    for path in &diff.changed_paths {
        if seen_paths.insert(path.as_str()) {
            all_paths.push(path.as_str());
        }
    }
    for entry in &diff.entries {
        if seen_paths.insert(entry.path.as_str()) {
            all_paths.push(entry.path.as_str());
        }
    }
    for change in &diff.buttons.changes {
        if let Some(button) = change.after.as_ref().or(change.before.as_ref())
            && seen_paths.insert(button.path.as_str())
        {
            all_paths.push(button.path.as_str());
        }
    }

    let mut cases = Vec::new();
    let mut impact_rows = Vec::new();
    let mut warnings = Vec::new();
    for path in all_paths {
        progress.check()?;
        let path_authorities = authorities.get(path).map(Vec::as_slice).unwrap_or(&[]);
        let mut functions: Vec<String> = diff
            .entries
            .iter()
            .filter(|entry| entry.path == path)
            .map(|entry| one_line(&entry.name))
            .collect();
        functions.sort();
        functions.dedup();
        let mut buttons: Vec<String> = diff
            .buttons
            .changes
            .iter()
            .filter_map(|change| change.after.as_ref().or(change.before.as_ref()))
            .filter(|button| button.path == path)
            .map(|button| one_line(&button.name))
            .collect();
        buttons.sort();
        buttons.dedup();
        let callers: Vec<String> = impact
            .l2_dependencies
            .iter()
            .filter(|f| f.path.as_deref() == Some(path) || f.via.as_deref() == Some(path))
            .map(|f| one_line(&f.label))
            .collect();
        let sys_surfaces: Vec<String> = impact
            .l3_system
            .iter()
            .filter(|f| f.path.as_deref() == Some(path) || f.via.as_deref() == Some(path))
            .map(|f| one_line(&f.label))
            .collect();

        let layers = classify_surface_layers(path, !buttons.is_empty());
        let (matched_reqs, req_warning) = catalog
            .map(|cat| match_requirements_for_path(path, &functions, &callers, &sys_surfaces, cat))
            .unwrap_or_default();
        if let Some(warning) = req_warning {
            warnings.push(warning);
        }

        let mut req_labels: Vec<String> =
            path_authorities.iter().map(|a| (*a).to_string()).collect();
        for req in &matched_reqs {
            if !req_labels.contains(&req.requirement_id) {
                req_labels.push(req.requirement_id.clone());
            }
        }
        let req_label = if req_labels.is_empty() {
            "Unmapped — review requirements".to_string()
        } else {
            req_labels.join(", ")
        };

        let risk = risk_for_layers(
            &layers,
            path,
            !path_authorities.is_empty() || !matched_reqs.is_empty(),
        );
        let mut recommended = Vec::new();
        let mut affected_surfaces: Vec<String> = layers.iter().map(|s| (*s).to_string()).collect();
        affected_surfaces.extend(callers.iter().cloned());
        affected_surfaces.extend(sys_surfaces.iter().cloned());

        let caller_summary = if callers.is_empty() {
            "direct".to_string()
        } else {
            callers.join(", ")
        };
        let fn_summary = if functions.is_empty() {
            "module behavior".to_string()
        } else {
            functions.join(", ")
        };

        for req in &matched_reqs {
            let brain = crate::qa_workflow::brain::analyze_requirement(req);
            if brain.cases.len() > MAX_BRAIN_CASES_PER_REQ {
                warnings.push(format!(
                    "Requirement `{}` on `{}` generated {} candidate cases; capped at {}.",
                    one_line(&req.requirement_id),
                    one_line(path),
                    brain.cases.len(),
                    MAX_BRAIN_CASES_PER_REQ
                ));
            }
            if brain.cases.is_empty() {
                recommended.push("Regression testing".to_string());
                cases.push(CandidateCase {
                    id: format!("COMMIT-QA-{:03}", cases.len() + 1),
                    kind: "business",
                    subject: one_line(path),
                    procedure: format!(
                        "[{}] Verify {} on {} (Callers: {}; Surfaces: {}).",
                        one_line(&req.requirement_id),
                        fn_summary,
                        one_line(&req.business_condition),
                        caller_summary,
                        layers.join(", ")
                    ),
                    expected: one_line(&req.expected_result),
                    requirement_evidence: Some(req.source_ref.clone()),
                    status: "draft",
                });
            } else {
                for tc in brain.cases.iter().take(MAX_BRAIN_CASES_PER_REQ) {
                    recommended.push(tc.technique.label().to_string());
                    cases.push(CandidateCase {
                        id: format!("COMMIT-QA-{:03}", cases.len() + 1),
                        kind: "business",
                        subject: one_line(path),
                        procedure: format!(
                            "[{}] {} on {} (Callers: {}; Surfaces: {}). {}",
                            one_line(&req.requirement_id),
                            tc.title,
                            fn_summary,
                            caller_summary,
                            layers.join(", "),
                            tc.steps.join(" -> ")
                        ),
                        expected: tc.expected.clone(),
                        requirement_evidence: Some(req.source_ref.clone()),
                        status: "draft",
                    });
                }
            }
        }

        if matched_reqs.is_empty() {
            let caller_note = if callers.is_empty() {
                String::new()
            } else {
                format!(" Trace callers: {}.", callers.join(", "))
            };
            let surface_note = if sys_surfaces.is_empty() {
                String::new()
            } else {
                format!(" System surfaces: {}.", sys_surfaces.join(", "))
            };
            let btn_note = if buttons.is_empty() {
                String::new()
            } else {
                format!(" Affected controls: {}.", buttons.join(", "))
            };
            let kind = if layers.contains(&"ui_screen_or_form") {
                "ui"
            } else if layers.contains(&"database_migration") {
                "database"
            } else if layers.contains(&"api_contract") {
                "api"
            } else {
                "regression"
            };
            let guidance = layer_action_guidance(&layers);
            let joined_authorities = (!path_authorities.is_empty()).then(|| {
                path_authorities
                    .iter()
                    .map(|a| one_line(a))
                    .collect::<Vec<_>>()
                    .join("; ")
            });
            recommended.push(format!("{kind} regression ({})", layers.join(", ")));
            cases.push(CandidateCase {
                id: format!("COMMIT-QA-{:03}", cases.len() + 1),
                kind,
                subject: one_line(path),
                procedure: format!(
                    "Verify {fn_summary} across {}: {guidance}.{caller_note}{surface_note}{btn_note}",
                    layers.join(", ")
                ),
                expected: joined_authorities
                    .as_deref()
                    .map(|a| format!("Satisfies approved rule {a} with independent state verification."))
                    .unwrap_or_else(|| {
                        "Verify against approved business requirement; do not assume implementation is correct."
                            .into()
                    }),
                requirement_evidence: joined_authorities,
                status: if !path_authorities.is_empty() {
                    "draft"
                } else {
                    "needs_approved_expectation"
                },
            });
        }

        recommended.sort();
        recommended.dedup();
        impact_rows.push(ImpactRow {
            change: if functions.is_empty() {
                one_line(path)
            } else {
                format!("{} ({})", one_line(path), functions.join(", "))
            },
            related_requirement: req_label,
            risk,
            recommended_tests: recommended.join("; "),
            affected_surfaces,
        });
    }
    Ok((cases, impact_rows, warnings))
}

fn commit_message(root: &std::path::Path, oid: &GitOid) -> Option<String> {
    let args = ["show", "--no-patch", "--format=%B", oid.as_str()].map(str::to_owned);
    let output = func_diff::run_sanitized_git(root, &args, 4096).ok()?;
    (output.exit_code == Some(0) && !output.stdout_exceeded).then(|| {
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .chars()
            .take(1200)
            .collect()
    })
}

fn write_citation(output: &mut String, hit: &ReportHit) {
    let _ = writeln!(
        output,
        "- {} · lines {}–{} · {} · {} · SHA-256 `{}`",
        one_line(&hit.name),
        hit.start_line,
        hit.end_line,
        hit.origin,
        hit.kind,
        hit.sha256
    );
    let excerpt: String = one_line(&hit.text).chars().take(280).collect();
    let _ = writeln!(output, "  > {excerpt}");
}

fn one_line(text: &str) -> String {
    text.replace(['\r', '\n', '`'], " ")
}

fn review_dir(workspace: &str) -> Result<PathBuf, String> {
    let base = crate::runtime::resolve_qa_data_subdir("commit-reviews")?;
    std::fs::create_dir_all(&base).map_err(|error| error.to_string())?;
    if std::fs::canonicalize(&base).map_err(|error| error.to_string())? != base {
        return Err("The commit review evidence folder is redirected.".into());
    }
    let directory = base.join(format!(
        "{workspace}-{}-{}-{}",
        crate::runtime::epoch_ms_now(),
        std::process::id(),
        NEXT_REVIEW.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&directory).map_err(|error| error.to_string())?;
    Ok(directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_candidate_and_reports_missing_execution_evidence() -> Result<(), String> {
        let temp = crate::gitops::clone::DisposableCloneDir::create(None)
            .map_err(|error| error.to_string())?;
        let repo = temp.path();
        let git = |args: &[&str]| {
            let result = func_diff::run_sanitized_git(
                repo,
                &args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>(),
                4096,
            )?;
            if result.exit_code == Some(0) {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&result.stderr).into_owned())
            }
        };
        git(&["init", "--initial-branch=main"])?;
        let save = |label: &str| {
            std::fs::write(repo.join("App.tsx"), format!(r#"export function App() {{ return <button data-testid="quote">{label}</button>; }}"#))
            .map_err(|error| error.to_string())
        };
        let commit = |message, body| {
            git(&[
                "-c",
                "user.name=Synthetic QA",
                "-c",
                "user.email=qa@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.hooksPath=NUL",
                "commit",
                "-m",
                message,
                "-m",
                body,
            ])
        };
        save("Quote")?;
        git(&["add", "App.tsx"])?;
        commit("Base", "Synthetic baseline")?;
        git(&["checkout", "-b", "candidate"])?;
        save("Calculate quote")?;
        git(&["add", "App.tsx"])?;
        commit(
            "Change checkout button",
            "Maintain the checkout calculation.",
        )?;
        let workspace = super::super::register(repo)?;
        report_knowledge::import_report(
            &workspace.id,
            "Checkout BA.md",
            report_knowledge::ReportKind::BusinessAnalysis,
            "The checkout calculation requires an approved total.",
            false,
        )?;
        let local_only = report_knowledge::summarize_test_reports(
            &workspace.id,
            "checkout calculation",
            false,
            &RunProgress::default(),
        )?;
        assert!(local_only.reports.is_empty());
        let report = review(
            CommitReviewRequest {
                workspace_id: workspace.id,
                base: "main".into(),
                head: "candidate".into(),
                report_query: Some("checkout calculation".into()),
                gemini: false,
                run_candidate: true,
                run_checkout_reference: false,
            },
            &RunProgress::default(),
        )?;
        assert_ne!(report.base_oid, report.head_oid);
        assert_eq!(report.verdict, "unable_to_verify");
        assert!(!report.cases.is_empty());
        assert_eq!(report.impact_rows.len(), 1);
        assert!(
            report
                .markdown
                .contains("Maintain the checkout calculation.")
        );
        assert!(report.markdown.contains("Checkout BA.md"));
        assert!(report.markdown.contains("No matching user story passage"));
        assert!(
            report.markdown.contains("Button") || report.markdown.contains("Static button changed")
        );
        assert!(PathBuf::from(&report.directory).join("QA.md").is_file());
        Ok(())
    }

    #[test]
    fn plan_cases_processes_all_changed_paths_beyond_eight_with_layer_risks() {
        let changed_paths: Vec<String> = (1..=12)
            .map(|i| match i {
                1 => "src/services/order_calc.rs".into(),
                2 => "src/services/inventory_update.rs".into(),
                3 => "src/auth/role_permission.rs".into(),
                4 => "migrations/004_orders.sql".into(),
                5 => "src/api/orders_controller.rs".into(),
                6 => "src/views/CustomerForm.tsx".into(),
                _ => format!("src/module_{i}.rs"),
            })
            .collect();
        let diff = func_diff::FunctionDiffReport {
            schema_version: 1,
            base_rev: "main".into(),
            head_rev: "feat".into(),
            base_oid: "1111111".into(),
            head_oid: "2222222".into(),
            changed_paths,
            skipped_files: vec![],
            truncated: false,
            summary: Default::default(),
            entries: vec![],
            buttons: Default::default(),
        };
        let impact = crate::blast_radius::BlastRadiusReport {
            base_commit: "1111111".into(),
            head_commit: "2222222".into(),
            base_graph_revision: "g1".into(),
            head_graph_revision: "g2".into(),
            l1_code: Default::default(),
            l2_dependencies: Default::default(),
            l3_system: Default::default(),
            l4_business: Default::default(),
            l5_tests: Default::default(),
            unknowns: Default::default(),
            decision: crate::blast_radius::ScopeDecision::Focused,
            unable_to_verify: false,
        };
        let authorities = std::collections::BTreeMap::new();
        let (cases, rows) =
            plan_cases_with_impact(&diff, &impact, &authorities, None, &RunProgress::default())
                .unwrap();
        assert_eq!(rows.len(), 12);
        assert_eq!(cases.len(), 12);
        assert_eq!(rows[1].risk, "Critical");
        assert_eq!(rows[2].risk, "Critical");
        assert_eq!(rows[3].risk, "Critical");
        assert_eq!(rows[0].risk, "High");
        assert_eq!(rows[4].risk, "High");
        assert!(
            cases
                .iter()
                .all(|c| !c.procedure.contains("Exercise altered behavior"))
        );
    }

    fn make_req(
        id: &str,
        module: &str,
        section: &str,
        condition: &str,
        expected: &str,
    ) -> report_knowledge::requirements_catalog::RequirementRecord {
        report_knowledge::requirements_catalog::RequirementRecord {
            requirement_id: id.into(),
            module: module.into(),
            source_document: "Synthetic_BA.md".into(),
            page: Some(1),
            section: section.into(),
            actor: "Operator".into(),
            preconditions: "Authenticated operator".into(),
            business_condition: condition.into(),
            expected_result: expected.into(),
            related_story: Some(format!("US-{id}")),
            related_cases: vec![],
            approval_status: "approved".into(),
            version: "1.0".into(),
            source_ref: format!("Synthetic_BA.md#{id}"),
            full_text: format!("{module} {section} {condition} {expected}"),
        }
    }

    #[test]
    fn large_diff_maps_all_paths_and_links_last_impacted_requirement() {
        let changed_paths: Vec<String> = (1..=11)
            .map(|i| format!("src/services/generic_handler_{i}.rs"))
            .chain(std::iter::once(
                "src/billing/invoice_settlement.rs".to_string(),
            ))
            .collect();
        let diff = func_diff::FunctionDiffReport {
            schema_version: 1,
            base_rev: "main".into(),
            head_rev: "feat".into(),
            base_oid: "1111111".into(),
            head_oid: "2222222".into(),
            changed_paths,
            skipped_files: vec![],
            truncated: false,
            summary: Default::default(),
            entries: vec![func_diff::FunctionDiffEntry {
                path: "src/billing/invoice_settlement.rs".into(),
                previous_path: None,
                name: "settle_invoice".into(),
                previous_name: None,
                kind: "function".into(),
                change_kind: func_diff::FunctionChangeKind::BodyModified,
                signature_before: None,
                signature_after: None,
                visibility_before: None,
                visibility_after: None,
                body_changed: true,
                start_line_before: Some(10),
                end_line_before: Some(30),
                start_line_after: Some(10),
                end_line_after: Some(35),
                lines_delta: 5,
                complexity_before: Some(2),
                complexity_after: Some(3),
                complexity_delta: 1,
                body_fingerprint_before: None,
                body_fingerprint_after: None,
            }],
            buttons: Default::default(),
        };
        let impact = crate::blast_radius::BlastRadiusReport {
            base_commit: "1111111".into(),
            head_commit: "2222222".into(),
            base_graph_revision: "g1".into(),
            head_graph_revision: "g2".into(),
            l1_code: Default::default(),
            l2_dependencies: Default::default(),
            l3_system: Default::default(),
            l4_business: Default::default(),
            l5_tests: Default::default(),
            unknowns: Default::default(),
            decision: crate::blast_radius::ScopeDecision::BroadenRegression,
            unable_to_verify: false,
        };
        let catalog = report_knowledge::requirements_catalog::RequirementCatalog {
            workspace_id: "ws-test".into(),
            total_requirements: 6,
            total_stories: 6,
            total_documented_cases: 0,
            conflicts: vec![],
            records: vec![
                make_req(
                    "REQ-001",
                    "Source",
                    "Handlers",
                    "Service source check",
                    "Passes",
                ),
                make_req(
                    "REQ-002",
                    "Source",
                    "Routing",
                    "Service source route",
                    "Routes",
                ),
                make_req("REQ-003", "Source", "Logging", "Service source log", "Logs"),
                make_req("REQ-004", "Billing", "Tax", "Tax rate lookup", "Applied"),
                make_req(
                    "REQ-005",
                    "Billing",
                    "Discount",
                    "Coupon discount",
                    "Applied",
                ),
                make_req(
                    "REQ-099",
                    "Billing",
                    "Invoice Settlement",
                    "settle_invoice must reject negative settlement amount",
                    "Settlement rejected with validation error",
                ),
            ],
        };
        let authorities = std::collections::BTreeMap::new();
        let (cases_a, rows_a, _) = plan_cases_with_impact_detailed(
            &diff,
            &impact,
            &authorities,
            Some(&catalog),
            &RunProgress::default(),
        )
        .unwrap();
        let (cases_b, rows_b, _) = plan_cases_with_impact_detailed(
            &diff,
            &impact,
            &authorities,
            Some(&catalog),
            &RunProgress::default(),
        )
        .unwrap();

        assert_eq!(rows_a.len(), 12);
        assert_eq!(rows_a.len(), rows_b.len());
        assert_eq!(cases_a.len(), cases_b.len());
        for (a, b) in rows_a.iter().zip(rows_b.iter()) {
            assert_eq!(a.change, b.change);
            assert_eq!(a.related_requirement, b.related_requirement);
            assert_eq!(a.recommended_tests, b.recommended_tests);
        }
        let last_row = rows_a.last().unwrap();
        assert!(
            last_row
                .change
                .contains("src/billing/invoice_settlement.rs")
        );
        assert!(last_row.related_requirement.contains("REQ-099"));
        assert!(cases_a.iter().any(|c| {
            c.subject == "src/billing/invoice_settlement.rs"
                && c.procedure.contains("REQ-099")
                && c.procedure.contains("settle_invoice")
                && c.requirement_evidence.as_deref() == Some("Synthetic_BA.md#REQ-099")
        }));
    }

    #[test]
    fn explicit_partial_warnings_reported_when_limits_exceeded() {
        let diff = func_diff::FunctionDiffReport {
            schema_version: 1,
            base_rev: "main".into(),
            head_rev: "feat".into(),
            base_oid: "1111111".into(),
            head_oid: "2222222".into(),
            changed_paths: vec!["src/billing/settlement_calc.rs".into()],
            skipped_files: vec![],
            truncated: true,
            summary: Default::default(),
            entries: vec![],
            buttons: Default::default(),
        };
        let impact = crate::blast_radius::BlastRadiusReport {
            base_commit: "1111111".into(),
            head_commit: "2222222".into(),
            base_graph_revision: "g1".into(),
            head_graph_revision: "g2".into(),
            l1_code: Default::default(),
            l2_dependencies: Default::default(),
            l3_system: Default::default(),
            l4_business: Default::default(),
            l5_tests: Default::default(),
            unknowns: Default::default(),
            decision: crate::blast_radius::ScopeDecision::Focused,
            unable_to_verify: false,
        };
        let records = (1..=15)
            .map(|i| {
                make_req(
                    &format!("REQ-{i:03}"),
                    "Billing",
                    "Settlement",
                    "settlement_calc must validate amount > 0 and role permission and duplicate submission",
                    "Rejected if invalid",
                )
            })
            .collect();
        let catalog = report_knowledge::requirements_catalog::RequirementCatalog {
            workspace_id: "ws-limit".into(),
            total_requirements: 15,
            total_stories: 15,
            total_documented_cases: 0,
            conflicts: vec![],
            records,
        };
        let authorities = std::collections::BTreeMap::new();
        let (_, _, warnings) = plan_cases_with_impact_detailed(
            &diff,
            &impact,
            &authorities,
            Some(&catalog),
            &RunProgress::default(),
        )
        .unwrap();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("matched 15 requirements; capped at 12"))
        );
    }
}
