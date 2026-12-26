//! Progressive BA document analysis and human-confirmed defect/Jira similarity search.

use super::retrieval::{SearchConfig, SearchStrategy, extract_query_terms, lexical_score_simple};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize)]
pub struct SectionCoverageItem {
    pub section: String,
    pub chunk_count: usize,
    pub requirement_ids: Vec<String>,
    pub has_acceptance_criteria: bool,
    pub processed: bool,
    pub source_refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProgressiveBaAnalysis {
    pub workspace_id: String,
    pub total_documents: usize,
    pub total_sections: usize,
    pub processed_sections: usize,
    pub unprocessed_sections: Vec<String>,
    pub missing_acceptance_criteria: Vec<String>,
    pub requirement_ids_found: Vec<String>,
    pub sections: Vec<SectionCoverageItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SimilarRecordHit {
    pub record_id: String,
    pub title: String,
    pub source_ref: String,
    pub score: f64,
    pub cosine_similarity: Option<f64>,
    pub excerpt: String,
    pub requires_human_confirmation: bool,
    pub auto_close_allowed: bool,
}

/// Progressively scan all active BA / user story chunks in a workspace so top-K retrieval
/// is never mistaken for full-document coverage.
pub fn analyze_ba_document_coverage(
    workspace_id: &str,
    processed_section_names: &[String],
) -> Result<ProgressiveBaAnalysis, String> {
    let db = super::open(workspace_id)?;
    let mut stmt = db
        .prepare(
            "SELECT r.id, r.name, c.parent_section, c.requirement_ids, c.source_ref, c.text, c.start_line, c.end_line
             FROM chunk c
             JOIN report r ON r.id = c.report_id
             WHERE r.is_active = 1 AND r.kind IN ('business_analysis', 'user_stories')
             ORDER BY r.id ASC, c.ordinal ASC",
        )
        .map_err(|e| e.to_string())?;

    let processed_set: BTreeSet<String> = processed_section_names
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();

    let mut doc_ids = BTreeSet::new();
    let mut sections_map: BTreeMap<String, SectionCoverageItem> = BTreeMap::new();
    let mut all_req_ids = BTreeSet::new();

    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let doc_id: i64 = row.get(0).map_err(|e| e.to_string())?;
        let doc_name: String = row.get(1).map_err(|e| e.to_string())?;
        let parent_section: String = row
            .get::<_, Option<String>>(2)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let req_ids_raw: String = row
            .get::<_, Option<String>>(3)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let source_ref: String = row
            .get::<_, Option<String>>(4)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let text: String = row.get(5).map_err(|e| e.to_string())?;
        let start_line: i64 = row.get(6).map_err(|e| e.to_string())?;
        let end_line: i64 = row.get(7).map_err(|e| e.to_string())?;

        doc_ids.insert(doc_id);
        let section_key = if parent_section.trim().is_empty() {
            format!("{doc_name} (root)")
        } else {
            parent_section
        };
        let s_ref = if source_ref.trim().is_empty() {
            format!("{doc_name}:{start_line}-{end_line}")
        } else {
            source_ref
        };
        let lower = text.to_ascii_lowercase();
        let has_ac = has_structural_acceptance_criteria(&lower, &text);

        let mut chunk_reqs: Vec<String> = if req_ids_raw.trim().starts_with('[') {
            serde_json::from_str(&req_ids_raw).unwrap_or_default()
        } else {
            req_ids_raw.split_whitespace().map(str::to_string).collect()
        };
        for id in &chunk_reqs {
            all_req_ids.insert(id.clone());
        }

        let is_processed =
            processed_set.is_empty() || processed_set.contains(&section_key.to_ascii_lowercase());

        let entry =
            sections_map
                .entry(section_key.clone())
                .or_insert_with(|| SectionCoverageItem {
                    section: section_key,
                    chunk_count: 0,
                    requirement_ids: Vec::new(),
                    has_acceptance_criteria: false,
                    processed: is_processed,
                    source_refs: Vec::new(),
                });
        entry.chunk_count += 1;
        entry.has_acceptance_criteria |= has_ac;
        entry.processed &= is_processed;
        for id in chunk_reqs.drain(..) {
            if !entry.requirement_ids.contains(&id) {
                entry.requirement_ids.push(id);
            }
        }
        if entry.source_refs.len() < 8 && !entry.source_refs.contains(&s_ref) {
            entry.source_refs.push(s_ref);
        }
    }

    let sections: Vec<SectionCoverageItem> = sections_map.into_values().collect();
    let unprocessed_sections: Vec<String> = sections
        .iter()
        .filter(|s| !s.processed)
        .map(|s| s.section.clone())
        .collect();
    let missing_acceptance_criteria: Vec<String> = sections
        .iter()
        .filter(|s| !s.requirement_ids.is_empty() && !s.has_acceptance_criteria)
        .map(|s| s.section.clone())
        .collect();
    let processed_sections = sections.len().saturating_sub(unprocessed_sections.len());

    Ok(ProgressiveBaAnalysis {
        workspace_id: workspace_id.to_string(),
        total_documents: doc_ids.len(),
        total_sections: sections.len(),
        processed_sections,
        unprocessed_sections,
        missing_acceptance_criteria,
        requirement_ids_found: all_req_ids.into_iter().collect(),
        sections,
    })
}

/// Find potentially related historical defects or Jira items using the shared hybrid retrieval service
/// plus local defect records. Always requires human confirmation before linking duplicates.
pub fn find_similar_defects_or_jira(
    workspace_id: &str,
    query: &str,
    strategy: SearchStrategy,
    top_k: usize,
) -> Result<Vec<SimilarRecordHit>, String> {
    let config = SearchConfig {
        strategy,
        final_results: top_k.clamp(1, 10),
        current_only: true,
        ..Default::default()
    };
    let progress = crate::run_progress::RunProgress::default();
    let search = super::search_with_config(workspace_id, query, &config, &progress)?;
    let mut results: Vec<SimilarRecordHit> = search
        .hits
        .into_iter()
        .map(|hit| SimilarRecordHit {
            record_id: hit
                .requirement_ids
                .first()
                .cloned()
                .unwrap_or_else(|| format!("{}#{}", hit.name, hit.chunk_ordinal)),
            title: if hit.parent_section.is_empty() {
                hit.name.clone()
            } else {
                hit.parent_section.clone()
            },
            source_ref: if hit.source_ref.is_empty() {
                format!("{}:{}-{}", hit.name, hit.start_line, hit.end_line)
            } else {
                hit.source_ref
            },
            score: hit.score.unwrap_or(0.0),
            cosine_similarity: hit.cosine_similarity,
            excerpt: super::select_matched_span(&hit.text, query, 280),
            requires_human_confirmation: true,
            auto_close_allowed: false,
        })
        .collect();

    // Also check persisted local defects in the workspace defect log.
    if let Ok(defects) = crate::defects::list_defects(&crate::defects::DefectFilter::default()) {
        let terms = extract_query_terms(query);
        for d in defects {
            let combined = format!("{} {} {}", d.title, d.actual, d.expected);
            let hits = lexical_score_simple(&combined, &terms);
            if hits > 0 {
                results.push(SimilarRecordHit {
                    record_id: d.id.clone(),
                    title: d.title.clone(),
                    source_ref: format!("defects:{}", d.id),
                    score: hits as f64,
                    cosine_similarity: None,
                    excerpt: super::select_matched_span(&d.actual, query, 240),
                    requires_human_confirmation: true,
                    auto_close_allowed: false,
                });
            }
        }
    }

    results.sort_by(|a, b| b.score.total_cmp(&a.score));
    results.truncate(top_k.clamp(1, 10));
    Ok(results)
}

fn has_structural_acceptance_criteria(lower: &str, raw: &str) -> bool {
    if lower.contains("acceptance criteria")
        || (lower.contains("given ") && lower.contains("when ") && lower.contains("then "))
        || lower.contains("ac-")
    {
        return true;
    }
    raw.lines().any(|line| {
        let trimmed = line.trim();
        let l = trimmed.to_ascii_lowercase();
        l.starts_with("expected:")
            || l.starts_with("expected result:")
            || l.starts_with("verify:")
            || l.starts_with("validation:")
            || ((l.contains(" must ") || l.contains(" shall "))
                && (l.contains("reject")
                    || l.contains("requir")
                    || l.contains("return")
                    || l.contains("display")
                    || l.contains("allow")
                    || l.contains("prevent")
                    || l.contains("fail")))
    })
}
