use super::{TrackedProvider, extract_json_payload, report_knowledge as reports};
use crate::agent::provider::{
    ChatMessage, MultiProviderClient, ProviderAdapter, ProviderConfig, ProviderKind,
};
use crate::run_progress::RunProgress;
use reports::retrieval::{SearchConfig, SearchStrategy};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt::Write as _;

#[derive(Deserialize)]
struct GroundedReply {
    answer: String,
    citations: Vec<usize>,
}

pub(crate) fn answer(
    workspace: &str,
    question: &str,
    draft: bool,
    prior: Option<&[Value]>,
    authorized_strategy: Option<SearchStrategy>,
    progress: &RunProgress,
) -> Result<reports::ReportSummary, String> {
    let mut reply = answer_from_reports(
        workspace,
        question,
        draft,
        prior,
        authorized_strategy,
        progress,
    )?;
    let lower = question.to_ascii_lowercase();
    let compare_source = lower.contains("compare")
        && (lower.contains("implementation") || lower.contains("source code"));
    if compare_source && !draft {
        match super::explain_project(workspace, question, &[], progress) {
            Ok(source) => {
                let _ = write!(
                    reply.answer,
                    "\n\n**Source analysis**\n\n{}",
                    source.summary
                );
                for function in source.functions.iter().take(3) {
                    let _ = write!(
                        reply.answer,
                        "\n\n- `{}:{}–{}`",
                        function.path, function.start_line, function.end_line
                    );
                }
            }
            Err(_) => {
                progress.check()?;
                reply
                    .answer
                    .push_str("\n\nSource analysis is unavailable for this comparison.");
            }
        }
    }
    Ok(reply)
}

fn topic(query: &str) -> Vec<String> {
    reports::retrieval::extract_query_terms(query)
        .into_iter()
        .filter(|term| {
            !term.chars().all(|c| c.is_ascii_digit())
                && !matches!(
                    term.as_str(),
                    "list"
                        | "down"
                        | "any"
                        | "all"
                        | "every"
                        | "case"
                        | "testcase"
                        | "show"
                        | "available"
                        | "existing"
                        | "find"
                        | "enumerate"
                        | "catalog"
                        | "documented"
                        | "acceptance"
                        | "criteria"
                        | "acoding"
                        | "according"
                        | "many"
                        | "based"
                        | "related"
                        | "contain"
                        | "exist"
                        | "with"
                        | "uploaded"
                        | "give"
                        | "there"
                        | "our"
                        | "this"
                        | "these"
                        | "those"
                        | "page"
                        | "limit"
                        | "offset"
                        | "workspace"
                        | "project"
                        | "imported"
                        | "could"
                        | "would"
                        | "want"
                        | "need"
                        | "flow"
                        | "module"
                        | "testing"
                )
        })
        .collect()
}

pub(crate) fn catalog_query<'a>(question: &'a str, prior: impl Iterator<Item = &'a str>) -> String {
    use reports::requirements_catalog::catalog_request;
    if catalog_request(question).is_none() || !topic(question).is_empty() {
        return question.to_owned();
    }
    for request in std::iter::once(question).chain(prior).take(8) {
        if catalog_request(request).is_none() {
            break;
        }
        let terms = topic(request);
        if !terms.is_empty() {
            return format!("{question} for {}", terms.join(" "));
        }
        if request
            .split_whitespace()
            .any(|w| w.eq_ignore_ascii_case("all") || w.eq_ignore_ascii_case("every"))
        {
            break;
        }
    }
    question.to_owned()
}

fn matches_topic(terms: &[String], text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    terms.iter().all(|term| lower.contains(term))
}

fn story_list(
    catalog: &reports::requirements_catalog::RequirementCatalog,
    terms: &[String],
) -> String {
    let mut stories = std::collections::BTreeMap::new();
    for record in &catalog.records {
        let id = &record.requirement_id;
        if !id.starts_with("US-") && !id.starts_with("STORY-") && !id.starts_with("JIRA-") {
            continue;
        }
        let heading = record.full_text.lines().find_map(|line| {
            let line = line.trim_start_matches(['#', ' ', '|']);
            let rest = line.strip_prefix(id)?;
            let title = rest.trim_start_matches([' ', '·', '—', '-', ':', '|']);
            (!title.is_empty() && title.len() < rest.len()).then_some(title)
        });
        let title = heading.unwrap_or(&record.expected_result);
        if !matches_topic(terms, &format!("{id} {} {title}", record.module)) {
            continue;
        }
        let row = format!(
            "- **{id}** {} ({})",
            title.chars().take(220).collect::<String>(),
            record.source_ref
        );
        if heading.is_some() {
            stories.insert(id, row);
        } else {
            stories.entry(id).or_insert(row);
        }
    }
    format!(
        "User stories catalog ({} total)\n\n{}",
        stories.len(),
        stories.into_values().collect::<Vec<_>>().join("\n")
    )
}

fn try_structured_retrieval(
    workspace: &str,
    query: &str,
) -> Result<Option<reports::ReportSummary>, String> {
    use reports::requirements_catalog::{
        RetrievalMode, compare_document_versions, detect_retrieval_mode,
        extract_documented_test_cases, extract_requirements_catalog, lookup_exact_identifier,
    };
    let mode = detect_retrieval_mode(query);
    let terms = topic(query);
    match mode {
        RetrievalMode::HybridSemanticSearch => Ok(None),
        RetrievalMode::ExactIdentifierLookup(id) => {
            let records = lookup_exact_identifier(workspace, &id)?;
            if records.is_empty() {
                return Ok(None);
            }
            let mut out = format!("Exact lookup for `{id}` ({} match(es)):\n", records.len());
            for r in &records {
                let page_str = r.page.map(|p| format!(" p.{p}")).unwrap_or_default();
                let _ = writeln!(
                    out,
                    "- **{}** ({}{} · {}) — Expected: {}",
                    r.requirement_id,
                    r.source_document,
                    page_str,
                    r.approval_status,
                    if r.expected_result.is_empty() {
                        &r.full_text
                    } else {
                        &r.expected_result
                    }
                );
            }
            Ok(Some(reports::ReportSummary {
                answer: out,
                reports: Vec::new(),
            }))
        }
        RetrievalMode::EnumerateUserStories => {
            let catalog = extract_requirements_catalog(workspace)?;
            Ok(Some(reports::ReportSummary {
                answer: story_list(&catalog, &terms),
                reports: Vec::new(),
            }))
        }
        RetrievalMode::EnumerateRequirements => {
            let mut catalog = extract_requirements_catalog(workspace)?;
            catalog.records.retain(|r| {
                matches_topic(
                    &terms,
                    &format!("{} {} {}", r.requirement_id, r.module, r.expected_result),
                )
            });
            let mut out = format!(
                "Requirements catalog ({} matching records, {} catalog conflicts)\n",
                catalog.records.len(),
                catalog.conflicts.len()
            );
            for r in &catalog.records {
                let _ = writeln!(
                    out,
                    "- **{}** [{}] ({} · {}) — {}",
                    r.requirement_id,
                    r.module,
                    r.source_ref,
                    r.approval_status,
                    if r.expected_result.is_empty() {
                        r.business_condition.as_str()
                    } else {
                        r.expected_result.as_str()
                    }
                );
            }
            Ok(Some(reports::ReportSummary {
                answer: out,
                reports: Vec::new(),
            }))
        }
        RetrievalMode::EnumerateTestCases => {
            let mut cases = extract_documented_test_cases(workspace)?;
            cases.retain(|c| {
                matches_topic(
                    &terms,
                    &format!(
                        "{} {} {} {} {}",
                        c.id,
                        c.module,
                        c.title,
                        c.expected_result,
                        c.requirement_ids.join(" ")
                    ),
                )
            });
            let mut out = format_documented_test_cases_reply(&cases, query);
            if cases.is_empty() {
                let catalog = extract_requirements_catalog(workspace)?;
                out.push_str("\n\n");
                out.push_str(&story_list(&catalog, &terms));
            }
            Ok(Some(reports::ReportSummary {
                answer: out,
                reports: Vec::new(),
            }))
        }
        RetrievalMode::ProgressiveSectionAnalysis => {
            let analysis = reports::progressive::analyze_ba_document_coverage(workspace, &[])?;
            let mut out = format!(
                "Progressive BA analysis: {} document(s), {} section(s), {} requirement ID(s).\n",
                analysis.total_documents,
                analysis.total_sections,
                analysis.requirement_ids_found.len()
            );
            if !analysis.missing_acceptance_criteria.is_empty() {
                let _ = writeln!(
                    out,
                    "Sections missing acceptance criteria: {}",
                    analysis.missing_acceptance_criteria.join(", ")
                );
            }
            Ok(Some(reports::ReportSummary {
                answer: out,
                reports: Vec::new(),
            }))
        }
        RetrievalMode::VersionComparison => {
            let diffs = compare_document_versions(workspace)?;
            let mut out = if diffs.is_empty() {
                "No superseded document versions available to compare.".to_string()
            } else {
                format!("Version comparison ({} document(s)):\n", diffs.len())
            };
            for d in diffs {
                let _ = writeln!(
                    out,
                    "- **{}** v{} → v{}: +{} added, -{} removed, ~{} modified",
                    d.document_name,
                    d.old_version,
                    d.new_version,
                    d.added_ids.len(),
                    d.removed_ids.len(),
                    d.modified_ids.len()
                );
            }
            Ok(Some(reports::ReportSummary {
                answer: out,
                reports: Vec::new(),
            }))
        }
        RetrievalMode::CrossDocumentConflict => {
            let catalog = extract_requirements_catalog(workspace)?;
            let mut out = if catalog.conflicts.is_empty() {
                "No conflicting requirement definitions detected across active documents."
                    .to_string()
            } else {
                format!(
                    "Conflicting requirements detected ({}):\n",
                    catalog.conflicts.len()
                )
            };
            for c in &catalog.conflicts {
                let _ = writeln!(out, "- **{}**: {}", c.requirement_id, c.summary);
            }
            Ok(Some(reports::ReportSummary {
                answer: out,
                reports: Vec::new(),
            }))
        }
    }
}

fn answer_from_reports(
    workspace: &str,
    question: &str,
    draft: bool,
    prior: Option<&[Value]>,
    authorized_strategy: Option<SearchStrategy>,
    progress: &RunProgress,
) -> Result<reports::ReportSummary, String> {
    progress.check()?;
    progress.phase("Looking up evidence in workspace reports")?;
    let (command, query) = question
        .split_once(char::is_whitespace)
        .unwrap_or((question, ""));
    let command = command.to_ascii_lowercase();
    if command == "/reports-summary" {
        return reports::summarize_test_reports(
            workspace,
            query,
            authorized_strategy.is_some_and(|s| s != SearchStrategy::Keyword),
            progress,
        );
    }
    let explicit = matches!(command.as_str(), "/reports" | "/reports-gemini");
    let mut changed = false;
    let mut search_note = None;
    let mut hits = if let Some(prior) = prior {
        let mut hits = Vec::new();
        for value in prior.iter().take(6) {
            if let Ok(reference) = serde_json::from_value(value.clone())
                && let Some(hit) = reports::reopen_current(workspace, &reference)?
            {
                hits.push(hit);
            } else {
                changed = true;
            }
        }
        hits
    } else {
        let query = if explicit { query } else { question };
        if !draft && let Some(structured) = try_structured_retrieval(workspace, query)? {
            return Ok(structured);
        }
        let strategy = if command == "/reports-gemini" {
            SearchStrategy::Hybrid
        } else {
            authorized_strategy.unwrap_or(SearchStrategy::Keyword)
        };
        if strategy != SearchStrategy::Keyword {
            let config = SearchConfig {
                strategy,
                current_only: true,
                ..SearchConfig::from_env()
            };
            let result = reports::search_with_config(workspace, query, &config, progress)?;
            search_note = Some(if result.mode_used == "keyword_only" {
                "Search used local keywords because vector search was unavailable."
            } else if strategy == SearchStrategy::Semantic {
                "Search used semantic retrieval."
            } else {
                "Search used hybrid retrieval."
            });
            result.hits
        } else {
            let Some(hits) =
                crate::agent::coordinator::lookup_workspace_reports(workspace, query, progress)?
            else {
                return Ok(reports::ReportSummary {
                    answer: "This workspace has no report index. Import a report to search it."
                        .into(),
                    reports: Vec::new(),
                });
            };
            hits
        }
    };
    let lower = question.to_ascii_lowercase();
    let missing_story = (lower.contains("user stories") || lower.contains("user story"))
        && !hits
            .iter()
            .any(|hit| hit.kind == "user_stories" && hit.origin == "imported_reference");
    if hits.is_empty() || changed {
        return Ok(reports::ReportSummary {
            answer: if changed {
                "Evidence unavailable. A cited passage has changed or is missing. Ask about the rule again to retrieve current evidence."
            } else if prior.is_some() {
                "Which rule should I use? Ask about a report requirement in this conversation first."
            } else if missing_story {
                "No matching user story was found in this workspace."
            } else {
                "No report passages matched this question. Name the rule or report to look up."
            }.into(),
            reports: Vec::new(),
        });
    }
    hits.truncate(3);
    // On follow-up drafts, revalidate current active workspace policies for competing rules.
    if prior.is_some()
        && let Some(first_hit) = hits.first()
        && let Ok(Some(current_hits)) = crate::agent::coordinator::lookup_workspace_reports(
            workspace,
            &first_hit.text,
            progress,
        )
    {
        for extra in current_hits {
            if !hits.iter().any(|h| h.sha256 == extra.sha256) {
                hits.push(extra);
            }
        }
    }
    let conflict = detect_policy_conflict(&hits);
    let mut answer = if missing_story {
        "No matching imported user story was found. Related report excerpts are below.".into()
    } else if explicit {
        "Matching report evidence".into()
    } else if let Some(note) = &conflict
        && draft
    {
        note.clone()
    } else {
        let fallback = if draft {
            format!(
                "Drafting from these excerpts requires a permitted local model. Editable local draft template (expectations open):\n\n{}",
                offline_draft_template(question, &hits)
            )
        } else {
            "The workspace reports contain these passages.".into()
        };
        let mut body = match synthesize(question, draft, &hits, progress) {
            Ok(Some(answer)) => answer,
            Ok(None) => fallback,
            Err(error) => {
                progress.check()?;
                format!(
                    "{fallback}\n\nReport generation failed: {}",
                    crate::run_progress::public_message(&error)
                )
            }
        };
        if let Some(note) = conflict {
            body = format!("{note}\n\n{body}");
        }
        body
    };
    if !explicit {
        for (index, hit) in hits.iter().enumerate() {
            let label = if !hit.is_active {
                format!("Historical report excerpt (v{})", hit.version)
            } else if hit.origin == "generated_draft" {
                format!("Generated draft (v{})", hit.version)
            } else {
                format!("Report excerpt (v{})", hit.version)
            };
            answer.push_str(&format!("\n\n**[R{}] {label}**\n\n", index + 1));
            let excerpt = reports::select_matched_span(&hit.text, question, 600);
            for line in excerpt.lines() {
                answer.push_str("> ");
                answer.push_str(line);
                answer.push('\n');
            }
        }
    }
    if let Some(note) = search_note {
        write!(answer, "\n\n{note}").expect("writing to a String");
    }
    progress.check()?;
    Ok(reports::ReportSummary {
        answer,
        reports: hits,
    })
}

fn synthesize(
    question: &str,
    draft: bool,
    hits: &[reports::ReportHit],
    progress: &RunProgress,
) -> Result<Option<String>, String> {
    let dotenv = crate::ai::active_dotenv_path();
    let Ok(config) = ProviderConfig::from_env_and_dotenv(None, None, dotenv.as_deref()) else {
        return Ok(None);
    };
    // The direct HTTP adapter independently rejects non-loopback HTTP addresses.
    if config.provider != ProviderKind::LocalModel
        || !config.api_base.starts_with("http://")
        || progress.requires_local_qa()
    {
        return Ok(None);
    }
    let excerpts: Vec<_> = hits
        .iter()
        .enumerate()
        .map(|(index, hit)| {
            json!({
                "id": index + 1,
                "text": reports::select_matched_span(&hit.text, question, 600),
                "origin": hit.origin,
                "kind": hit.kind,
                "version": hit.version,
            })
        })
        .collect();
    let response = TrackedProvider {
        client: MultiProviderClient::new(config).without_acp_mcp(),
        progress,
        phase: "Generating from workspace report evidence",
    }
    .complete(
        include_str!("../../prompts/qa-chat/reports.md"),
        &[ChatMessage::user(crate::ai::scrub_secret(
            &json!({
                "task": if draft { "draft" } else { "answer" },
                "question": question, "excerpts": excerpts,
            })
            .to_string(),
            None,
        ))],
        &[],
        "workspace_reports",
    )?;
    if response.text.trim().is_empty() {
        return Err("The local model returned no answer.".into());
    }
    let result: GroundedReply = serde_json::from_str(extract_json_payload(&response.text))
        .map_err(|_| "The local model did not return a grounded report response.")?;
    if result.answer.trim().is_empty()
        || result.answer.len() > 8_000
        || result.answer.contains("[R")
        || result.citations.is_empty()
        || result
            .citations
            .iter()
            .any(|id| !(1..=hits.len()).contains(id))
    {
        return Err("The local model returned unusable report citations.".into());
    }
    if !draft
        && numbers(&result.answer).any(|number| {
            !result
                .citations
                .iter()
                .any(|id| numbers(&hits[id - 1].text).any(|value| value == number))
        })
    {
        return Err("The local model returned a number unsupported by its citations.".into());
    }
    let refs = result
        .citations
        .iter()
        .map(|id| format!("[R{id}]"))
        .collect::<Vec<_>>()
        .join(" ");
    let answer = crate::run_progress::public_message(&result.answer);
    Ok(Some(if draft {
        format!("**Draft test cases**\n\n{answer}\n\nEvidence {refs}\n\nNo tests were run.")
    } else {
        format!("{answer}\n\nEvidence {refs}")
    }))
}

fn offline_draft_template(question: &str, _hits: &[reports::ReportHit]) -> String {
    let citation = "R1";
    format!(
        "- **Draft case (unreviewed):** {question}\n- **Preconditions:** Registered synthetic workspace with cited policy [{citation}].\n- **Synthetic input:** Boundary values derived from [{citation}].\n- **Steps:** Submit synthetic input and inspect observed status and persisted state.\n- **Expected outcome:** Open expectation — review [{citation}] and resolve any conflicting rules before running."
    )
}

fn detect_policy_conflict(hits: &[reports::ReportHit]) -> Option<String> {
    if hits.len() < 2 {
        return None;
    }
    let first = &hits[0];
    let first_nums: Vec<String> = deadline_numbers(&first.text);
    if first_nums.is_empty() {
        return None;
    }
    for (idx, other) in hits.iter().enumerate().skip(1) {
        if other.name == first.name && other.sha256 == first.sha256 {
            continue;
        }
        let other_nums: Vec<String> = deadline_numbers(&other.text);
        if !other_nums.is_empty() && other_nums != first_nums {
            return Some(format!(
                "Conflicting current policies detected between [R1] (`{}`) and [R{}] (`{}`): values `{}` vs `{}`. Choose which policy governs before using either as a test expectation.",
                first.name,
                idx + 1,
                other.name,
                first_nums.join(", "),
                other_nums.join(", ")
            ));
        }
    }
    None
}

fn deadline_numbers(text: &str) -> Vec<String> {
    let words: Vec<String> = text
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '.')
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let is_unit = |w: &str| {
        matches!(
            w,
            "day"
                | "days"
                | "hour"
                | "hours"
                | "week"
                | "weeks"
                | "month"
                | "months"
                | "year"
                | "years"
        )
    };
    let mut found = Vec::new();
    for i in 0..words.len() {
        if words[i].bytes().any(|b| b.is_ascii_digit()) && words[i].parse::<f64>().is_ok() {
            let prev_unit = i > 0 && is_unit(&words[i - 1]);
            let next_unit = i + 1 < words.len() && is_unit(&words[i + 1]);
            if prev_unit || next_unit {
                found.push(words[i].clone());
            }
        }
    }
    found
}

fn numbers(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '.' && ch != '-')
        .map(|value| value.trim_end_matches('.'))
        .filter(|value| value.bytes().any(|ch| ch.is_ascii_digit()) && value.parse::<f64>().is_ok())
}

fn parse_chat_pagination(query: &str, default_limit: usize) -> (usize, usize) {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| {
            t.trim_matches(|c: char| !c.is_ascii_alphanumeric())
                .to_ascii_lowercase()
        })
        .filter(|t| !t.is_empty())
        .collect();

    let mut limit = default_limit;
    let mut page: Option<usize> = None;
    let mut offset: Option<usize> = None;

    for i in 0..tokens.len() {
        if tokens[i] == "limit"
            && let Some(val) = tokens.get(i + 1).and_then(|s| s.parse::<usize>().ok())
        {
            limit = val.clamp(1, 200);
        } else if tokens[i] == "page"
            && let Some(val) = tokens.get(i + 1).and_then(|s| s.parse::<usize>().ok())
        {
            page = Some(val.max(1));
        } else if tokens[i] == "offset"
            && let Some(val) = tokens.get(i + 1).and_then(|s| s.parse::<usize>().ok())
        {
            offset = Some(val);
        }
    }

    let resolved_offset =
        offset.unwrap_or_else(|| page.map_or(0, |p| (p - 1).saturating_mul(limit)));
    (resolved_offset, limit)
}

fn format_documented_test_cases_reply(
    cases: &[reports::requirements_catalog::DocumentedTestCase],
    query: &str,
) -> String {
    let total = cases.len();
    if total == 0 {
        return "No matching documented test cases were found in the active reports.".to_string();
    }

    let (raw_offset, limit) = parse_chat_pagination(query, 50);
    if raw_offset >= total {
        return format!(
            "Documented test cases ({total} total): offset {raw_offset} is past the end of the catalog."
        );
    }

    let end = (raw_offset + limit).min(total);
    let page_items = &cases[raw_offset..end];
    let is_paginated = raw_offset > 0 || end < total;

    let mut out = if is_paginated {
        format!(
            "Documented test cases ({total} total, showing {}–{}):\n",
            raw_offset + 1,
            end
        )
    } else {
        format!("Documented test cases ({total} total):\n")
    };

    for c in page_items {
        let source = if c.source_ref.trim().is_empty() {
            c.source_document.as_str()
        } else {
            c.source_ref.as_str()
        };
        if c.title.trim().is_empty() {
            let _ = writeln!(out, "- **{}** ({} · {})", c.id, source, c.approval_status);
        } else {
            let _ = writeln!(
                out,
                "- **{}**: {} ({} · {})",
                c.id, c.title, source, c.approval_status
            );
        }
        if !c.expected_result.is_empty() && c.expected_result != c.title {
            let _ = writeln!(out, "  - {}", c.expected_result);
        }
        if !c.requirement_ids.is_empty() {
            let _ = writeln!(out, "  - Linked to {}", c.requirement_ids.join(", "));
        }
    }

    if end < total {
        let next_page = (end / limit) + 1;
        let _ = write!(
            out,
            "\nShowing {}–{} of {total}. Ask for \"list test cases page {next_page}\" (or \"offset {end}\") to view more.",
            raw_offset + 1,
            end
        );
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use reports::requirements_catalog::DocumentedTestCase;

    #[test]
    fn catalog_scope_is_conversational_and_resettable() {
        let first = "have any test cases acoding to test the order";
        let next = "can you list down the test cases";
        assert_eq!(topic(&catalog_query(next, [first].into_iter())), ["order"]);
        assert_eq!(
            topic(&catalog_query(
                "list user stories",
                [next, first].into_iter()
            )),
            ["order"]
        );
        assert_eq!(
            catalog_query("list all user stories", [first].into_iter()),
            "list all user stories"
        );
        assert_eq!(catalog_query(next, ["hello", first].into_iter()), next);
        assert_eq!(
            topic(&catalog_query(
                "show inventory test cases",
                [first].into_iter()
            )),
            ["inventory"]
        );
    }

    #[test]
    #[ignore = "requires the configured ERP workspace with the imported BA and user story PDFs"]
    fn erp_catalog_chat() -> Result<(), String> {
        let path =
            crate::ai::repo_dotenv_value("QA_ERP_TEST_PROJECT").ok_or("Missing ERP workspace")?;
        let workspace = crate::workspace::register(std::path::Path::new(&path))?;
        let first = "have any test cases acoding to test the order";
        let next = "can you list down the test cases";
        for (question, prior, count) in [
            (first, vec![], 13),
            (next, vec![first], 13),
            ("list user stories", vec![next, first], 4),
            ("list all user stories", vec![first], 14),
        ] {
            assert_eq!(
                crate::agent::chat_intent(question),
                crate::agent::ChatIntent::Report
            );
            let query = catalog_query(question, prior.into_iter());
            let result = answer(
                &workspace.id,
                &query,
                false,
                None,
                Some(SearchStrategy::Hybrid),
                &RunProgress::default(),
            )?;
            eprintln!(
                "{} {}",
                query,
                result.answer.lines().next().unwrap_or_default()
            );
            assert!(
                result.answer.contains(&format!("({count} total)")),
                "{}",
                result.answer.lines().next().unwrap_or_default()
            );
            assert!(result.answer.contains("User-Stories-and-AC.pdf"));
            if count == 13 {
                assert!(
                    result.answer.contains("AC-02A")
                        && result.answer.contains("3,348")
                        && result.answer.contains("AC-04C")
                );
                assert!(!result.answer.contains("[Page "));
            } else {
                assert!(result.answer.contains("Enter a customer order"));
            }
        }
        Ok(())
    }

    #[test]
    fn formats_documented_test_cases_with_titles_sources_full_count_and_pagination() {
        let cases = vec![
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
            DocumentedTestCase {
                id: "TC-ORD-041".into(),
                title: "Manager approves order above 5000".into(),
                module: "Orders".into(),
                requirement_ids: vec!["BR-ORD-014".into()],
                source_document: "Order_Spec.md".into(),
                source_ref: "Order_Spec.md:17-22".into(),
                expected_result: "Approved".into(),
                approval_status: "Approved".into(),
            },
            DocumentedTestCase {
                id: "TC-ORD-042".into(),
                title: "Auto-approve within limit".into(),
                module: "Orders".into(),
                requirement_ids: vec!["BR-ORD-014".into()],
                source_document: "Order_Spec.md".into(),
                source_ref: "Order_Spec.md:23-28".into(),
                expected_result: "Approved".into(),
                approval_status: "Imported".into(),
            },
        ];

        let full = format_documented_test_cases_reply(&cases, "list documented test cases");
        assert!(full.contains("Documented test cases (3 total):"));
        assert!(
            full.contains("**AC-01A**: Reject missing tax ID (Order_Spec.md:10-16 · Approved)")
        );
        assert!(full.contains("**TC-ORD-041**: Manager approves order above 5000"));

        let page1 = format_documented_test_cases_reply(&cases, "list test cases limit 2 page 1");
        assert!(page1.contains("Documented test cases (3 total, showing 1–2):"));
        assert!(page1.contains("AC-01A"));
        assert!(page1.contains("TC-ORD-041"));
        assert!(!page1.contains("TC-ORD-042"));
        assert!(page1.contains("page 2"));

        let page2 = format_documented_test_cases_reply(&cases, "list test cases limit 2 page 2");
        assert!(page2.contains("Documented test cases (3 total, showing 3–3):"));
        assert!(page2.contains("TC-ORD-042"));
        assert!(!page2.contains("AC-01A"));
    }
}
