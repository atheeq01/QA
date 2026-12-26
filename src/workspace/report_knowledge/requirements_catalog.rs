//! Structured requirements catalog, relationship linking, conflict detection,
//! version comparison, and intent-routed retrieval modes.

use super::chunker::{extract_requirement_ids, is_structured_identifier};
use rusqlite::{Connection, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize)]
pub struct RequirementRecord {
    pub requirement_id: String,
    pub module: String,
    pub source_document: String,
    pub page: Option<usize>,
    pub section: String,
    pub actor: String,
    pub preconditions: String,
    pub business_condition: String,
    pub expected_result: String,
    pub related_story: Option<String>,
    pub related_cases: Vec<String>,
    pub approval_status: String,
    pub version: String,
    pub source_ref: String,
    pub full_text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequirementConflict {
    pub requirement_id: String,
    pub documents: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DocumentedTestCase {
    pub id: String,
    pub title: String,
    pub module: String,
    pub requirement_ids: Vec<String>,
    pub source_document: String,
    pub source_ref: String,
    pub expected_result: String,
    pub approval_status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequirementCatalog {
    pub workspace_id: String,
    pub total_requirements: usize,
    pub total_stories: usize,
    pub total_documented_cases: usize,
    pub conflicts: Vec<RequirementConflict>,
    pub records: Vec<RequirementRecord>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VersionDiffEntry {
    pub document_name: String,
    pub old_version: i64,
    pub new_version: i64,
    pub added_ids: Vec<String>,
    pub removed_ids: Vec<String>,
    pub modified_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetrievalMode {
    ExactIdentifierLookup(String),
    EnumerateUserStories,
    EnumerateRequirements,
    EnumerateTestCases,
    ProgressiveSectionAnalysis,
    VersionComparison,
    CrossDocumentConflict,
    HybridSemanticSearch,
}

pub(crate) fn catalog_request(query: &str) -> Option<RetrievalMode> {
    let lower = query.to_ascii_lowercase();
    let words: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    if words.iter().any(|word| {
        matches!(
            *word,
            "execute" | "run" | "rerun" | "replay" | "draft" | "generate" | "write"
        )
    }) {
        return None;
    }
    let listing = words.iter().any(|word| {
        matches!(
            *word,
            "list"
                | "show"
                | "available"
                | "existing"
                | "any"
                | "all"
                | "every"
                | "find"
                | "enumerate"
                | "catalog"
                | "documented"
        )
    });
    let cases = lower.contains("test case")
        || lower.contains("testcase")
        || lower.contains("acceptance case")
        || lower.contains("documented tests")
        || lower.contains("acceptance criteria");
    if cases
        && (listing
            || lower.starts_with("test cases")
            || words
                .iter()
                .any(|w| matches!(*w, "have" | "what" | "which" | "many" | "give" | "there")))
    {
        return Some(RetrievalMode::EnumerateTestCases);
    }
    if listing && (lower.contains("user stor") || lower.contains("stories")) {
        return Some(RetrievalMode::EnumerateUserStories);
    }
    if listing && lower.contains("requirement") && !lower.contains("conflict") {
        return Some(RetrievalMode::EnumerateRequirements);
    }
    None
}

/// Classify a user question into the appropriate retrieval strategy so exact IDs,
/// full catalog enumerations, version diffs, and conflict checks never rely solely on top-K RAG.
pub fn detect_retrieval_mode(query: &str) -> RetrievalMode {
    let trimmed = query.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(mode) = catalog_request(trimmed) {
        return mode;
    }

    for raw in trimmed.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_') {
        let token = raw.trim_matches(|c: char| c == '-' || c == '_');
        if token.len() >= 3 && is_structured_identifier(token) {
            return RetrievalMode::ExactIdentifierLookup(token.to_ascii_uppercase());
        }
    }

    if lower.contains("conflict") || lower.contains("contradict") || lower.contains("inconsisten") {
        return RetrievalMode::CrossDocumentConflict;
    }
    if lower.contains("what changed")
        || lower.contains("version ")
        || lower.contains("compare version")
        || lower.contains("v1") && lower.contains("v2")
    {
        return RetrievalMode::VersionComparison;
    }
    if (lower.contains("review") || lower.contains("analyze") || lower.contains("coverage"))
        && (lower.contains("entire") || lower.contains("whole") || lower.contains("all sections"))
    {
        return RetrievalMode::ProgressiveSectionAnalysis;
    }
    RetrievalMode::HybridSemanticSearch
}

fn parse_page_from_source_ref(source_ref: &str) -> Option<usize> {
    let idx = source_ref.find(" p.")?;
    let rest = &source_ref[idx + 3..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<usize>().ok()
}

pub(super) fn derive_module(req_id: &str, section: &str) -> String {
    let parts: Vec<&str> = req_id.split('-').collect();
    if parts.len() >= 3 && parts[1].len() >= 2 && parts[1].chars().all(|c| c.is_ascii_alphabetic())
    {
        return match parts[1].to_ascii_uppercase().as_str() {
            "ORD" => "Orders".into(),
            "INV" => "Inventory".into(),
            "PAY" => "Payments".into(),
            "CUS" => "Customers".into(),
            "SEC" | "AUTH" => "Security & Access".into(),
            "BIL" | "FIN" => "Billing & Finance".into(),
            other => other.to_string(),
        };
    }
    if !section.trim().is_empty() {
        return section
            .split('>')
            .next()
            .unwrap_or(section)
            .trim()
            .to_string();
    }
    "General".into()
}

fn extract_field_value(lines: &[&str], prefixes: &[&str]) -> String {
    for line in lines {
        let trimmed = line.trim().trim_start_matches(['-', '*', '|']).trim();
        let lower = trimmed.to_ascii_lowercase();
        for p in prefixes {
            if let Some(rest) = lower.strip_prefix(p) {
                let offset = trimmed.len() - rest.len();
                let val = trimmed[offset..].trim().trim_matches('|').trim();
                if !val.is_empty() {
                    return val.to_string();
                }
            }
        }
    }
    String::new()
}

fn extract_actor(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let explicit = extract_field_value(&lines, &["actor:", "role:", "user:", "persona:"]);
    if !explicit.is_empty() {
        return explicit;
    }
    let lower = text.to_ascii_lowercase();
    if let Some(idx) = lower.find("as a ") {
        let rest = &text[idx + 5..];
        let actor: String = rest
            .split([',', '\n', '.'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if !actor.is_empty() && actor.len() <= 60 {
            return actor;
        }
    }
    if let Some(idx) = lower.find("as an ") {
        let rest = &text[idx + 6..];
        let actor: String = rest
            .split([',', '\n', '.'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if !actor.is_empty() && actor.len() <= 60 {
            return actor;
        }
    }
    String::new()
}

fn extract_business_fields(text: &str) -> (String, String, String) {
    let lines: Vec<&str> = text.lines().collect();
    let mut preconditions =
        extract_field_value(&lines, &["precondition:", "preconditions:", "given "]);
    let mut condition = extract_field_value(
        &lines,
        &["business condition:", "condition:", "when ", "trigger:"],
    );
    let mut expected = extract_field_value(
        &lines,
        &[
            "expected result:",
            "expected:",
            "then ",
            "acceptance criteria:",
        ],
    );

    if expected.is_empty() {
        for line in &lines {
            let t = line.trim();
            let l = t.to_ascii_lowercase();
            if l.contains(" must ")
                || l.contains(" shall ")
                || l.contains(" rejected")
                || l.contains(" required")
                || l.contains(" receive ")
            {
                expected = t.to_string();
                break;
            }
        }
    }
    if condition.is_empty() {
        for line in &lines {
            let t = line.trim();
            let l = t.to_ascii_lowercase();
            if l.starts_with("if ")
                || l.contains(" above ")
                || l.contains(" exceeding ")
                || l.contains(" when ")
            {
                condition = t.to_string();
                break;
            }
        }
    }
    if preconditions.is_empty() {
        preconditions = extract_field_value(&lines, &["requires ", "active "]);
    }
    (preconditions, condition, expected)
}

pub fn extract_requirements_catalog(workspace_id: &str) -> Result<RequirementCatalog, String> {
    let db = super::open(workspace_id)?;
    extract_requirements_catalog_from_db(workspace_id, &db)
}

pub(crate) fn extract_requirements_catalog_from_db(
    workspace_id: &str,
    db: &Connection,
) -> Result<RequirementCatalog, String> {
    let mut stmt = db
        .prepare(
            "SELECT r.id, r.name, r.kind, r.version, r.approved, r.doc_version_label,
                    c.parent_section, c.requirement_ids, c.source_ref, c.text, c.chunk_hash,
                    c.start_line, c.end_line
             FROM chunk c
             JOIN report r ON r.id = c.report_id
             WHERE r.is_active = 1
             ORDER BY r.id ASC, c.ordinal ASC",
        )
        .map_err(|e| e.to_string())?;

    struct RawOccurrence {
        doc_id: i64,
        doc_name: String,
        kind: String,
        version_label: String,
        approved: bool,
        section: String,
        source_ref: String,
        text: String,
        chunk_hash: String,
        ids: Vec<String>,
    }

    let mut occurrences = Vec::new();
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let doc_id: i64 = row.get(0).map_err(|e| e.to_string())?;
        let doc_name: String = row.get(1).map_err(|e| e.to_string())?;
        let kind: String = row.get(2).map_err(|e| e.to_string())?;
        let version_num: i64 = row.get(3).map_err(|e| e.to_string())?;
        let approved: bool = row.get::<_, i64>(4).unwrap_or(0) != 0;
        let doc_ver: Option<String> = row.get(5).unwrap_or(None);
        let section: String = row
            .get::<_, Option<String>>(6)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let req_raw: String = row
            .get::<_, Option<String>>(7)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let s_ref_raw: String = row
            .get::<_, Option<String>>(8)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let text: String = row.get(9).map_err(|e| e.to_string())?;
        let chunk_hash: String = row
            .get::<_, Option<String>>(10)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let start_line: i64 = row.get(11).map_err(|e| e.to_string())?;
        let end_line: i64 = row.get(12).map_err(|e| e.to_string())?;

        let source_ref = if s_ref_raw.trim().is_empty() {
            format!("{doc_name}:{start_line}-{end_line}")
        } else {
            s_ref_raw
        };
        let mut ids: Vec<String> = if req_raw.trim().starts_with('[') {
            serde_json::from_str(&req_raw).unwrap_or_default()
        } else {
            Vec::new()
        };
        if ids.is_empty() {
            ids = extract_requirement_ids(&text);
        }
        // Assign stable internal reference if a requirement/story chunk has no predefined ID.
        if ids.is_empty()
            && matches!(kind.as_str(), "business_analysis" | "user_stories")
            && !text.trim().is_empty()
        {
            let mut h = Sha256::new();
            h.update(doc_name.as_bytes());
            h.update(section.as_bytes());
            h.update(text.as_bytes());
            let hex = format!("{:x}", h.finalize());
            ids.push(format!("REQ-AUTO-{}", hex[..8].to_ascii_uppercase()));
        }

        occurrences.push(RawOccurrence {
            doc_id,
            doc_name,
            kind,
            version_label: doc_ver.unwrap_or_else(|| format!("v{version_num}")),
            approved,
            section,
            source_ref,
            text,
            chunk_hash,
            ids,
        });
    }

    // Detect conflicts where the same ID appears in multiple active documents with different text hashes.
    let mut id_docs: BTreeMap<String, BTreeSet<(i64, String, String)>> = BTreeMap::new();
    for occ in &occurrences {
        for id in &occ.ids {
            id_docs.entry(id.to_ascii_uppercase()).or_default().insert((
                occ.doc_id,
                occ.doc_name.clone(),
                occ.chunk_hash.clone(),
            ));
        }
    }

    let mut conflict_ids = BTreeSet::new();
    let mut conflicts = Vec::new();
    for (id, set) in &id_docs {
        let doc_ids: BTreeSet<i64> = set.iter().map(|(d, _, _)| *d).collect();
        let hashes: BTreeSet<&str> = set.iter().map(|(_, _, h)| h.as_str()).collect();
        if doc_ids.len() > 1 && hashes.len() > 1 {
            conflict_ids.insert(id.clone());
            let docs: Vec<String> = set
                .iter()
                .map(|(_, n, _)| n.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            conflicts.push(RequirementConflict {
                requirement_id: id.clone(),
                documents: docs.clone(),
                summary: format!(
                    "{id} appears with differing definitions across active documents: {}. Clarification required.",
                    docs.join(", ")
                ),
            });
        }
    }

    let mut records = Vec::new();
    let mut stories_set = BTreeSet::new();
    let mut seen_record_keys = BTreeSet::new();

    for occ in &occurrences {
        let story_in_chunk = occ
            .ids
            .iter()
            .find(|id| {
                let u = id.to_ascii_uppercase();
                u.starts_with("US-") || u.starts_with("STORY-") || u.starts_with("JIRA-")
            })
            .cloned();
        let cases_in_chunk: Vec<String> = occ
            .ids
            .iter()
            .filter(|id| id.to_ascii_uppercase().starts_with("TC-"))
            .cloned()
            .collect();

        for id in &occ.ids {
            let upper = id.to_ascii_uppercase();
            if upper.starts_with("US-") || upper.starts_with("STORY-") || upper.starts_with("JIRA-")
            {
                stories_set.insert(upper.clone());
            }
            let key = (upper.clone(), occ.doc_id, occ.source_ref.clone());
            if !seen_record_keys.insert(key) {
                continue;
            }
            let (preconditions, business_condition, expected_result) =
                extract_business_fields(&occ.text);
            let approval_status = if conflict_ids.contains(&upper) {
                "Conflict — clarification required".to_string()
            } else if occ.approved {
                "Approved".to_string()
            } else if occ.kind == "imported_reference" {
                "Imported".to_string()
            } else {
                "Draft".to_string()
            };
            records.push(RequirementRecord {
                requirement_id: id.clone(),
                module: derive_module(id, &occ.section),
                source_document: occ.doc_name.clone(),
                page: parse_page_from_source_ref(&occ.source_ref),
                section: occ.section.clone(),
                actor: extract_actor(&occ.text),
                preconditions,
                business_condition,
                expected_result,
                related_story: story_in_chunk.clone().filter(|s| s != id),
                related_cases: cases_in_chunk
                    .iter()
                    .filter(|c| *c != id)
                    .cloned()
                    .collect(),
                approval_status,
                version: occ.version_label.clone(),
                source_ref: occ.source_ref.clone(),
                full_text: occ.text.clone(),
            });
        }
    }

    let documented_cases = extract_documented_test_cases_from_db(db)?;

    Ok(RequirementCatalog {
        workspace_id: workspace_id.to_string(),
        total_requirements: records.len(),
        total_stories: stories_set.len(),
        total_documented_cases: documented_cases.len(),
        conflicts,
        records,
    })
}

pub fn extract_documented_test_cases(
    workspace_id: &str,
) -> Result<Vec<DocumentedTestCase>, String> {
    let db = super::open(workspace_id)?;
    extract_documented_test_cases_from_db(&db)
}

pub(crate) fn extract_documented_test_cases_from_db(
    db: &Connection,
) -> Result<Vec<DocumentedTestCase>, String> {
    let mut stmt = db
        .prepare(
            "SELECT r.name, r.kind, r.approved, c.parent_section, c.source_ref, c.text,
                    c.start_line, c.end_line
             FROM chunk c
             JOIN report r ON r.id = c.report_id
             WHERE r.is_active = 1 AND r.origin = 'imported_reference'
             ORDER BY r.id ASC, c.ordinal ASC",
        )
        .map_err(|e| e.to_string())?;

    let mut cases: Vec<DocumentedTestCase> = Vec::new();
    let mut index_by_id: BTreeMap<String, usize> = BTreeMap::new();

    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let doc_name: String = row.get(0).map_err(|e| e.to_string())?;
        let kind: String = row.get(1).map_err(|e| e.to_string())?;
        let approved: bool = row.get::<_, i64>(2).unwrap_or(0) != 0;
        let section: String = row
            .get::<_, Option<String>>(3)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let s_ref_raw: String = row
            .get::<_, Option<String>>(4)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let text: String = row.get(5).map_err(|e| e.to_string())?;
        let start_line: i64 = row.get(6).map_err(|e| e.to_string())?;
        let end_line: i64 = row.get(7).map_err(|e| e.to_string())?;

        let source_ref = if s_ref_raw.trim().is_empty() {
            format!("{doc_name}:{start_line}-{end_line}")
        } else {
            s_ref_raw
        };
        let approval_status = if approved {
            "Approved".to_string()
        } else if kind == "imported_reference" {
            "Imported".to_string()
        } else {
            "Draft".to_string()
        };

        let mut parsed_cases = extract_table_documented_cases(
            &doc_name,
            &section,
            &source_ref,
            &approval_status,
            &text,
        );
        parsed_cases.extend(super::narrative::cases(
            &doc_name,
            &section,
            &source_ref,
            &approval_status,
            &text,
        ));
        for parsed in parsed_cases {
            let key = parsed.id.to_ascii_uppercase();
            if let Some(&idx) = index_by_id.get(&key) {
                let existing = &mut cases[idx];
                if existing.title.is_empty() && !parsed.title.is_empty() {
                    existing.title = parsed.title;
                }
                if existing.expected_result.is_empty() && !parsed.expected_result.is_empty() {
                    existing.expected_result = parsed.expected_result;
                }
                for req_id in parsed.requirement_ids {
                    if !existing
                        .requirement_ids
                        .iter()
                        .any(|r| r.eq_ignore_ascii_case(&req_id))
                    {
                        existing.requirement_ids.push(req_id);
                    }
                }
            } else {
                index_by_id.insert(key, cases.len());
                cases.push(parsed);
            }
        }
    }

    Ok(cases)
}

#[derive(Debug, Clone)]
struct TableColumns {
    id_col: usize,
    title_col: Option<usize>,
    expected_col: Option<usize>,
    module_col: Option<usize>,
    req_cols: Vec<usize>,
    is_case_table: bool,
}

fn clean_cell_text(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c: char| matches!(c, '*' | '`'))
        .trim()
        .to_string()
}

fn parse_pipe_cells(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.starts_with('|') {
        return None;
    }
    let inner = trimmed.trim_start_matches('|').trim_end_matches('|');
    let cells: Vec<String> = inner.split('|').map(clean_cell_text).collect();
    if cells.len() < 2 {
        return None;
    }
    Some(cells)
}

fn is_separator_row(cells: &[String]) -> bool {
    let mut has_dash = false;
    for cell in cells {
        let t = cell.trim();
        if t.is_empty() {
            continue;
        }
        if !t.chars().all(|c| c == '-' || c == ':') {
            return false;
        }
        if t.contains('-') {
            has_dash = true;
        }
    }
    has_dash
}

fn is_likely_header_row(cells: &[String]) -> bool {
    let Some(first) = cells.first() else {
        return false;
    };
    let first_clean = first.trim_matches(|c: char| matches!(c, '[' | ']' | ' '));
    if is_structured_identifier(first_clean) {
        return false;
    }
    let joined = cells.join(" ").to_ascii_lowercase();
    [
        "id",
        "case",
        "test",
        "title",
        "scenario",
        "expected",
        "description",
        "requirement",
        "status",
    ]
    .iter()
    .any(|kw| joined.contains(kw))
}

fn is_case_section_heading(section_lower: &str) -> bool {
    [
        "acceptance case",
        "acceptance test",
        "test case",
        "test scenario",
        "qa case",
        "verification case",
        "test matrix",
    ]
    .iter()
    .any(|kw| section_lower.contains(kw))
}

fn detect_table_columns(section_lower: &str, header_cells: Option<&[String]>) -> TableColumns {
    let section_is_case = is_case_section_heading(section_lower);
    let Some(headers) = header_cells else {
        return TableColumns {
            id_col: 0,
            title_col: Some(1),
            expected_col: Some(2),
            module_col: None,
            req_cols: Vec::new(),
            is_case_table: section_is_case,
        };
    };

    let lower_headers: Vec<String> = headers.iter().map(|h| h.to_ascii_lowercase()).collect();

    let id_col = lower_headers
        .iter()
        .position(|h| {
            matches!(
                h.as_str(),
                "case id"
                    | "test id"
                    | "test case id"
                    | "acceptance case"
                    | "acceptance case id"
                    | "tc id"
                    | "id"
                    | "#"
            ) || h.contains("case id")
                || h.contains("test id")
        })
        .unwrap_or(0);

    let title_col = lower_headers.iter().enumerate().find_map(|(idx, h)| {
        if idx == id_col {
            return None;
        }
        if h.contains("title")
            || h.contains("name")
            || h.contains("scenario")
            || h.contains("test case")
            || h.contains("summary")
            || h.contains("description")
            || h.contains("condition")
            || h.contains("steps")
        {
            Some(idx)
        } else {
            None
        }
    });

    let expected_col = lower_headers.iter().enumerate().find_map(|(idx, h)| {
        if idx == id_col {
            return None;
        }
        if h.contains("expected")
            || h.contains("outcome")
            || h.contains("result")
            || h.contains("pass criteria")
        {
            Some(idx)
        } else {
            None
        }
    });

    let module_col = lower_headers.iter().enumerate().find_map(|(idx, h)| {
        if idx == id_col {
            return None;
        }
        if h.contains("module") || h.contains("area") || h.contains("component") {
            Some(idx)
        } else {
            None
        }
    });

    let req_cols: Vec<usize> = lower_headers
        .iter()
        .enumerate()
        .filter_map(|(idx, h)| {
            if idx == id_col {
                return None;
            }
            if h.contains("req")
                || h.contains("story")
                || h.contains("trace")
                || h.contains("linked")
                || h.contains("ref")
            {
                Some(idx)
            } else {
                None
            }
        })
        .collect();

    let id_hdr = lower_headers.get(id_col).map(String::as_str).unwrap_or("");
    let header_explicit_case_id = id_hdr.contains("case")
        || id_hdr.contains("test")
        || id_hdr == "tc id"
        || id_hdr.contains("acceptance case");
    let has_case_structure = title_col.is_some() && expected_col.is_some();

    TableColumns {
        id_col,
        title_col: title_col.or_else(|| (headers.len() > 1 && id_col != 1).then_some(1)),
        expected_col,
        module_col,
        req_cols,
        is_case_table: section_is_case || header_explicit_case_id || has_case_structure,
    }
}

fn is_non_case_identifier(upper: &str) -> bool {
    [
        "BR-", "FR-", "NFR-", "US-", "STORY-", "JIRA-", "VR-", "ERR-", "RULE-", "REQ-",
    ]
    .iter()
    .any(|prefix| upper.starts_with(prefix))
}

fn is_explicit_test_case_id(upper: &str) -> bool {
    upper.starts_with("TC-") || upper.starts_with("CASE-") || upper.starts_with("TEST-")
}

fn is_acceptance_case_id(upper: &str) -> bool {
    upper.starts_with("AC-")
}

fn parse_row_case_id(raw_id: &str) -> (Option<String>, String) {
    let cleaned = raw_id
        .trim()
        .trim_matches(|c: char| matches!(c, '[' | ']' | '*' | '`' | ' '));
    if cleaned.is_empty() {
        return (None, String::new());
    }
    let token = cleaned
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| c == '-' || c == '_');
    if token.len() >= 3 && is_structured_identifier(token) {
        let rest = cleaned[token.len()..]
            .trim_start_matches([':', '-', ' '])
            .trim()
            .to_string();
        return (Some(token.to_ascii_uppercase()), rest);
    }
    (None, String::new())
}

fn extract_table_documented_cases(
    doc_name: &str,
    section: &str,
    source_ref: &str,
    approval_status: &str,
    text: &str,
) -> Vec<DocumentedTestCase> {
    let mut out = Vec::new();
    let section_lower = section.to_ascii_lowercase();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0usize;

    while i < lines.len() {
        let Some(first_cells) = parse_pipe_cells(lines[i]) else {
            i += 1;
            continue;
        };

        // Collect contiguous table rows.
        let mut table_rows: Vec<Vec<String>> = vec![first_cells];
        let mut j = i + 1;
        while j < lines.len() {
            if let Some(cells) = parse_pipe_cells(lines[j]) {
                // A repeated table header starts a fresh segment after overlap rows.
                if lines
                    .get(j + 1)
                    .and_then(|line| parse_pipe_cells(line))
                    .is_some_and(|next| is_separator_row(&next))
                    && is_likely_header_row(&cells)
                {
                    break;
                }
                table_rows.push(cells);
                j += 1;
            } else {
                break;
            }
        }
        i = j;

        if table_rows.is_empty() {
            continue;
        }

        let mut data_start = 0usize;
        let mut header_row: Option<&[String]> = None;
        if table_rows.len() >= 2 && is_separator_row(&table_rows[1]) {
            header_row = Some(&table_rows[0]);
            data_start = 2;
        } else if is_likely_header_row(&table_rows[0]) {
            header_row = Some(&table_rows[0]);
            data_start = 1;
        }

        let cols = detect_table_columns(&section_lower, header_row);

        for (idx, row) in table_rows.iter().enumerate().skip(data_start) {
            // A chunk may begin with an overlapping data row before the repeated header.
            if is_separator_row(row)
                || header_row == Some(row.as_slice())
                || table_rows
                    .get(idx + 1)
                    .is_some_and(|next| is_separator_row(next))
            {
                continue;
            }
            let raw_id = row.get(cols.id_col).map(String::as_str).unwrap_or("");
            let (parsed_id, id_remainder) = parse_row_case_id(raw_id);

            let mut title = cols
                .title_col
                .and_then(|idx| row.get(idx))
                .cloned()
                .unwrap_or_default();
            if title.is_empty() && !id_remainder.is_empty() {
                title = id_remainder;
            }

            let expected_result = cols
                .expected_col
                .and_then(|idx| row.get(idx))
                .cloned()
                .unwrap_or_default();

            let case_id = match parsed_id {
                Some(ref id) if is_non_case_identifier(id) => continue,
                Some(id) if is_explicit_test_case_id(&id) => id,
                Some(id) if is_acceptance_case_id(&id) && cols.is_case_table => id,
                Some(_) => continue,
                None => {
                    if !cols.is_case_table || (title.is_empty() && expected_result.is_empty()) {
                        continue;
                    }
                    let mut h = Sha256::new();
                    h.update(doc_name.as_bytes());
                    h.update(b"\0");
                    h.update(section.as_bytes());
                    h.update(b"\0");
                    h.update(title.as_bytes());
                    h.update(b"\0");
                    h.update(expected_result.as_bytes());
                    let hex = format!("{:x}", h.finalize());
                    format!("TC-ROW-{}", hex[..8].to_ascii_uppercase())
                }
            };

            if title.is_empty() && expected_result.is_empty() {
                continue;
            }
            if title.is_empty() {
                title = expected_result.clone();
            }

            let mut req_ids = BTreeSet::new();
            for &req_col in &cols.req_cols {
                if let Some(cell) = row.get(req_col) {
                    for id in extract_requirement_ids(cell) {
                        let upper = id.to_ascii_uppercase();
                        if !upper.eq_ignore_ascii_case(&case_id) {
                            req_ids.insert(upper);
                        }
                    }
                }
            }
            for (idx, cell) in row.iter().enumerate() {
                if idx == cols.id_col {
                    continue;
                }
                for id in extract_requirement_ids(cell) {
                    let upper = id.to_ascii_uppercase();
                    if is_non_case_identifier(&upper) {
                        req_ids.insert(upper);
                    }
                }
            }

            let module = cols
                .module_col
                .and_then(|idx| row.get(idx))
                .filter(|m| !m.is_empty())
                .cloned()
                .unwrap_or_else(|| derive_module(&case_id, section));

            out.push(DocumentedTestCase {
                id: case_id,
                title,
                module,
                requirement_ids: req_ids.into_iter().collect(),
                source_document: doc_name.to_string(),
                source_ref: source_ref.to_string(),
                expected_result,
                approval_status: approval_status.to_string(),
            });
        }
    }

    out
}

pub fn lookup_exact_identifier(
    workspace_id: &str,
    identifier: &str,
) -> Result<Vec<RequirementRecord>, String> {
    let target = identifier.trim().to_ascii_uppercase();
    let catalog = extract_requirements_catalog(workspace_id)?;
    Ok(catalog
        .records
        .into_iter()
        .filter(|r| {
            r.requirement_id.to_ascii_uppercase() == target
                || r.related_story
                    .as_deref()
                    .is_some_and(|s| s.to_ascii_uppercase() == target)
                || r.related_cases
                    .iter()
                    .any(|c| c.to_ascii_uppercase() == target)
        })
        .collect())
}

pub fn compare_document_versions(workspace_id: &str) -> Result<Vec<VersionDiffEntry>, String> {
    let db = super::open(workspace_id)?;
    let mut doc_stmt = db
        .prepare(
            "SELECT name, id, version FROM report
             WHERE publish_state IN ('active', 'superseded')
             ORDER BY name ASC, version ASC",
        )
        .map_err(|e| e.to_string())?;
    let mut by_name: BTreeMap<String, Vec<(i64, i64)>> = BTreeMap::new();
    let mut rows = doc_stmt.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let name: String = row.get(0).map_err(|e| e.to_string())?;
        let id: i64 = row.get(1).map_err(|e| e.to_string())?;
        let ver: i64 = row.get(2).map_err(|e| e.to_string())?;
        by_name.entry(name).or_default().push((id, ver));
    }

    let mut diffs = Vec::new();
    for (name, versions) in by_name {
        if versions.len() < 2 {
            continue;
        }
        let (old_id, old_ver) = versions[versions.len() - 2];
        let (new_id, new_ver) = versions[versions.len() - 1];
        let old_map = collect_id_hashes(&db, old_id)?;
        let new_map = collect_id_hashes(&db, new_id)?;
        let added_ids: Vec<String> = new_map
            .keys()
            .filter(|k| !old_map.contains_key(*k))
            .cloned()
            .collect();
        let removed_ids: Vec<String> = old_map
            .keys()
            .filter(|k| !new_map.contains_key(*k))
            .cloned()
            .collect();
        let modified_ids: Vec<String> = new_map
            .iter()
            .filter_map(|(k, h)| old_map.get(k).filter(|oh| *oh != h).map(|_| k.clone()))
            .collect();
        diffs.push(VersionDiffEntry {
            document_name: name,
            old_version: old_ver,
            new_version: new_ver,
            added_ids,
            removed_ids,
            modified_ids,
        });
    }
    Ok(diffs)
}

fn collect_id_hashes(db: &Connection, report_id: i64) -> Result<BTreeMap<String, String>, String> {
    let mut stmt = db
        .prepare("SELECT requirement_ids, chunk_hash FROM chunk WHERE report_id=?1")
        .map_err(|e| e.to_string())?;
    let mut map = BTreeMap::new();
    let mut rows = stmt.query(params![report_id]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let req_raw: String = row
            .get::<_, Option<String>>(0)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let hash: String = row
            .get::<_, Option<String>>(1)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        if let Ok(ids) = serde_json::from_str::<Vec<String>>(&req_raw) {
            for id in ids {
                map.entry(id).or_insert_with(|| hash.clone());
            }
        }
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_all_retrieval_modes_accurately() {
        assert_eq!(
            detect_retrieval_mode("Find BR-ORD-014"),
            RetrievalMode::ExactIdentifierLookup("BR-ORD-014".into())
        );
        assert_eq!(
            detect_retrieval_mode("Show all user stories"),
            RetrievalMode::EnumerateUserStories
        );
        assert_eq!(
            detect_retrieval_mode("Show all documented test cases"),
            RetrievalMode::EnumerateTestCases
        );
        assert_eq!(
            detect_retrieval_mode("Show all requirements"),
            RetrievalMode::EnumerateRequirements
        );
        assert_eq!(
            detect_retrieval_mode("Review the entire BA report"),
            RetrievalMode::ProgressiveSectionAnalysis
        );
        assert_eq!(
            detect_retrieval_mode("What changed in version 2?"),
            RetrievalMode::VersionComparison
        );
        assert_eq!(
            detect_retrieval_mode("Find conflicting requirements"),
            RetrievalMode::CrossDocumentConflict
        );
        assert_eq!(
            detect_retrieval_mode("Explain the payment workflow"),
            RetrievalMode::HybridSemanticSearch
        );
    }

    #[test]
    fn extracts_structured_records_auto_ids_and_cross_doc_conflicts() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE report (
                id INTEGER PRIMARY KEY, name TEXT NOT NULL, digest TEXT NOT NULL,
                kind TEXT NOT NULL, origin TEXT NOT NULL, version INTEGER NOT NULL DEFAULT 1,
                is_active INTEGER NOT NULL DEFAULT 1, approved INTEGER NOT NULL DEFAULT 1,
                doc_version_label TEXT);
             CREATE TABLE chunk (
                report_id INTEGER NOT NULL, ordinal INTEGER NOT NULL,
                start_line INTEGER NOT NULL, end_line INTEGER NOT NULL,
                text TEXT NOT NULL, parent_section TEXT NOT NULL DEFAULT '',
                requirement_ids TEXT NOT NULL DEFAULT '[]', source_ref TEXT NOT NULL DEFAULT '',
                chunk_hash TEXT NOT NULL DEFAULT '');",
        )
        .unwrap();
        db.execute(
            "INSERT INTO report(id, name, digest, kind, origin, version, is_active, approved, doc_version_label)
             VALUES (1, 'Sales_BRD.pdf', 'd1', 'business_analysis', 'imported_reference', 1, 1, 1, '2.1')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO report(id, name, digest, kind, origin, version, is_active, approved, doc_version_label)
             VALUES (2, 'Change_Request.md', 'd2', 'business_analysis', 'imported_reference', 1, 1, 0, '1.0')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO chunk(report_id, ordinal, start_line, end_line, text, parent_section, requirement_ids, source_ref, chunk_hash)
             VALUES (1, 0, 1, 8, 'As a Sales Officer, when credit limit exceeded, manager approval required. BR-ORD-014 US-ORD-022 TC-ORD-041', '4.2.3 Credit Control', '[\"BR-ORD-014\",\"US-ORD-022\",\"TC-ORD-041\"]', 'Sales_BRD.pdf p.37:1-8', 'hash1')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO chunk(report_id, ordinal, start_line, end_line, text, parent_section, requirement_ids, source_ref, chunk_hash)
             VALUES (2, 0, 1, 3, 'BR-ORD-014: Auto-approve up to 5000 without manager.', 'Amendments', '[\"BR-ORD-014\"]', 'Change_Request.md:1-3', 'hash2')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO chunk(report_id, ordinal, start_line, end_line, text, parent_section, requirement_ids, source_ref, chunk_hash)
             VALUES (1, 1, 9, 12, 'Orders must include a valid customer tax ID.', '4.2.4 Tax', '[]', 'Sales_BRD.pdf p.38:9-12', 'hash3')",
            [],
        )
        .unwrap();

        let catalog = extract_requirements_catalog_from_db("ws-test", &db).unwrap();
        assert_eq!(catalog.conflicts.len(), 1);
        assert_eq!(catalog.conflicts[0].requirement_id, "BR-ORD-014");
        assert!(
            catalog
                .records
                .iter()
                .any(|r| r.requirement_id == "BR-ORD-014"
                    && r.page == Some(37)
                    && r.related_story.as_deref() == Some("US-ORD-022"))
        );
        assert!(
            catalog
                .records
                .iter()
                .any(|r| r.requirement_id.starts_with("REQ-AUTO-"))
        );
    }

    #[test]
    fn extracts_documented_cases_from_tables_including_ac_and_excludes_references() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE report (
                id INTEGER PRIMARY KEY, name TEXT NOT NULL, digest TEXT NOT NULL,
                kind TEXT NOT NULL, origin TEXT NOT NULL, version INTEGER NOT NULL DEFAULT 1,
                is_active INTEGER NOT NULL DEFAULT 1, approved INTEGER NOT NULL DEFAULT 1,
                doc_version_label TEXT);
             CREATE TABLE chunk (
                report_id INTEGER NOT NULL, ordinal INTEGER NOT NULL,
                start_line INTEGER NOT NULL, end_line INTEGER NOT NULL,
                text TEXT NOT NULL, parent_section TEXT NOT NULL DEFAULT '',
                requirement_ids TEXT NOT NULL DEFAULT '[]', source_ref TEXT NOT NULL DEFAULT '',
                chunk_hash TEXT NOT NULL DEFAULT '');",
        )
        .unwrap();
        db.execute(
            "INSERT INTO report(id, name, digest, kind, origin, version, is_active, approved, doc_version_label)
             VALUES (1, 'Order_QA_Spec.md', 'd1', 'business_analysis', 'imported_reference', 1, 1, 1, '1.0')",
            [],
        )
        .unwrap();
        // Generated report should be ignored for imported documented cases.
        db.execute(
            "INSERT INTO report(id, name, digest, kind, origin, version, is_active, approved, doc_version_label)
             VALUES (2, 'Generated_Draft.md', 'd2', 'generated', 'workspace_generated', 1, 1, 0, '1.0')",
            [],
        )
        .unwrap();
        // Chunk 0: Requirement table + prose referencing TC-ORD-999 and AC-01A (mere references).
        db.execute(
            "INSERT INTO chunk(report_id, ordinal, start_line, end_line, text, parent_section, requirement_ids, source_ref, chunk_hash)
             VALUES (1, 0, 1, 8,
              '| Req ID | Description | Related Cases |\n| --- | --- | --- |\n| BR-ORD-014 | Credit check | TC-ORD-041, AC-01A |\n\nSee TC-ORD-999 and AC-99Z for notes.',
              '3.1 Business Rules', '[\"BR-ORD-014\",\"TC-ORD-041\",\"AC-01A\",\"TC-ORD-999\"]', 'Order_QA_Spec.md:1-8', 'h0')",
            [],
        )
        .unwrap();
        // Chunk 1: Acceptance cases table with AC-01A and a nameless row needing stable ID.
        db.execute(
            "INSERT INTO chunk(report_id, ordinal, start_line, end_line, text, parent_section, requirement_ids, source_ref, chunk_hash)
             VALUES (1, 1, 10, 16,
              '| Case ID | Title | Expected Result | Requirement |\n| --- | --- | --- | --- |\n| AC-01A | Reject missing tax ID | HTTP 400 error | BR-ORD-014 |\n| | Approve valid order | Order saved | BR-ORD-014 |',
              '4.1 Acceptance Cases', '[\"AC-01A\",\"BR-ORD-014\"]', 'Order_QA_Spec.md:10-16', 'h1')",
            [],
        )
        .unwrap();
        // Chunk 2: Overlapping chunk repeating AC-01A plus TC-ORD-041 (dedup check).
        db.execute(
            "INSERT INTO chunk(report_id, ordinal, start_line, end_line, text, parent_section, requirement_ids, source_ref, chunk_hash)
             VALUES (1, 2, 15, 22,
              '| Case ID | Title | Expected Result | Requirement |\n| --- | --- | --- | --- |\n| AC-01A | Reject missing tax ID | HTTP 400 error | BR-ORD-014 |\n| TC-ORD-041 | Manager approves > 5000 | Status Approved | BR-ORD-014 |',
              '4.1 Acceptance Cases', '[\"AC-01A\",\"TC-ORD-041\",\"BR-ORD-014\"]', 'Order_QA_Spec.md:15-22', 'h2')",
            [],
        )
        .unwrap();
        // Non-imported generated table should be ignored.
        db.execute(
            "INSERT INTO chunk(report_id, ordinal, start_line, end_line, text, parent_section, requirement_ids, source_ref, chunk_hash)
             VALUES (2, 0, 1, 5,
              '| Case ID | Title | Expected |\n| --- | --- | --- |\n| TC-GEN-01 | Generated case | Pass |',
              'Acceptance Cases', '[\"TC-GEN-01\"]', 'Generated_Draft.md:1-5', 'h3')",
            [],
        )
        .unwrap();

        let cases = extract_documented_test_cases_from_db(&db).unwrap();
        let ids: Vec<&str> = cases.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(cases.len(), 3, "expected 3 deduped cases, got {ids:?}");
        assert!(ids.contains(&"AC-01A"));
        assert!(ids.contains(&"TC-ORD-041"));
        assert!(!ids.contains(&"TC-ORD-999"));
        assert!(!ids.contains(&"AC-99Z"));
        assert!(!ids.contains(&"TC-GEN-01"));

        let ac = cases.iter().find(|c| c.id == "AC-01A").unwrap();
        assert_eq!(ac.title, "Reject missing tax ID");
        assert_eq!(ac.expected_result, "HTTP 400 error");
        assert_eq!(ac.source_ref, "Order_QA_Spec.md:10-16");
        assert_eq!(ac.requirement_ids, vec!["BR-ORD-014".to_string()]);

        // Stable ID for row without explicit ID is deterministic across repeated calls.
        let cases_again = extract_documented_test_cases_from_db(&db).unwrap();
        assert_eq!(cases, cases_again);

        let catalog = extract_requirements_catalog_from_db("ws-test", &db).unwrap();
        assert_eq!(catalog.total_documented_cases, 3);
    }
}
