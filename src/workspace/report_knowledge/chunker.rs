//! Business-aware, token-aware document chunking for BA reports and user stories.

use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// Target chunk size in estimated tokens.
pub const TARGET_CHUNK_TOKENS: usize = 500;
/// Overlap in estimated tokens when splitting long sections.
pub const OVERLAP_TOKENS: usize = 75;
/// Hard ceiling below `gemini-embedding-001`'s 2,048-token input limit to prevent silent truncation.
pub const MAX_CHUNK_TOKENS: usize = 1_800;
/// Hard byte ceiling per chunk for memory safety.
pub const MAX_CHUNK_BYTES: usize = 7_200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredChunk {
    pub ordinal: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
    pub chunk_hash: String,
    pub parent_section: String,
    pub requirement_ids: Vec<String>,
    pub source_ref: String,
    pub doc_version_label: Option<String>,
    pub token_estimate: usize,
}

/// Conservative token estimator: never underestimates English prose, code identifiers, or tables,
/// ensuring chunks validated against `MAX_CHUNK_TOKENS` stay safely under the 2,048-token API cap.
pub fn estimate_tokens(text: &str) -> usize {
    if text.trim().is_empty() {
        return 0;
    }
    let char_based = text.chars().count().div_ceil(3);
    let mut word_tokens = 0usize;
    for part in text.split_whitespace() {
        // Long identifiers/URLs/codes split into multiple subword tokens.
        let len = part.chars().count();
        word_tokens += len.div_ceil(4).max(1);
    }
    char_based.max(word_tokens)
}

/// Extract document-level version label if present in the first 60 lines.
pub fn extract_document_version(text: &str) -> Option<String> {
    for line in text.lines().take(60) {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        for prefix in [
            "document version:",
            "doc version:",
            "version:",
            "**version:**",
            "**document version:**",
        ] {
            if let Some(rest) = lower.strip_prefix(prefix) {
                let offset = trimmed.len() - rest.len();
                let val = trimmed[offset..].trim().trim_matches('*').trim();
                if !val.is_empty() && val.len() <= 64 {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

/// Extract business/functional/non-functional requirement IDs, user story IDs, Jira keys,
/// error codes, and rule IDs from a passage.
pub fn extract_requirement_ids(text: &str) -> Vec<String> {
    let mut ids = BTreeSet::new();
    for raw in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_') {
        let token = raw.trim_matches(|c: char| c == '-' || c == '_');
        if token.len() < 3 || token.len() > 40 {
            continue;
        }
        if is_structured_identifier(token) {
            ids.insert(token.to_string());
        }
    }
    ids.into_iter().collect()
}

pub fn is_structured_identifier(token: &str) -> bool {
    // Prefix-number patterns: BR-001, FR-12, NFR-03, US-101, JIRA-45, AC-1, VR-02, ERR-422, RULE-01
    if let Some((prefix, suffix)) = token.split_once('-')
        && !prefix.is_empty()
        && !suffix.is_empty()
        && prefix.len() <= 12
        && prefix
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && prefix.chars().any(|c| c.is_ascii_alphabetic())
        && suffix.chars().any(|c| c.is_ascii_digit())
        && suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return true;
    }
    // Underscore-separated error codes or snake_case DB/function identifiers with digits or ALL_CAPS
    if token.contains('_') {
        let upper_code = token
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            && token.chars().any(|c| c.is_ascii_alphabetic());
        if upper_code && token.len() >= 4 {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Heading(usize),
    TableRow,
    AcceptanceCriteria,
    RuleOrCondition,
    Blank,
    Prose,
}

fn classify_line(line: &str) -> BlockKind {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return BlockKind::Blank;
    }
    if trimmed.starts_with('#') {
        let level = trimmed.chars().take_while(|&c| c == '#').count();
        if level <= 6 && trimmed[level..].starts_with(' ') {
            return BlockKind::Heading(level);
        }
    }
    // Numbered section headings like "1. Overview" or "2.1.3 Refund Policy"
    if let Some((num, rest)) = trimmed.split_once(' ')
        && !rest.is_empty()
        && num.ends_with('.')
        && num
            .trim_end_matches('.')
            .split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        && rest.chars().next().is_some_and(char::is_alphabetic)
        && trimmed.len() <= 120
    {
        let level = num.trim_end_matches('.').split('.').count().min(6);
        return BlockKind::Heading(level);
    }
    if trimmed.starts_with('|') && trimmed.contains('|') {
        return BlockKind::TableRow;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("acceptance criteria")
        || lower.starts_with("given ")
        || lower.starts_with("when ")
        || lower.starts_with("then ")
        || lower.starts_with("and ")
        || lower.starts_with("ac-")
        || lower.starts_with("- ac-")
    {
        return BlockKind::AcceptanceCriteria;
    }
    if lower.starts_with("business rule")
        || lower.starts_with("precondition")
        || lower.starts_with("postcondition")
        || lower.starts_with("exception")
        || lower.starts_with("validation rule")
        || lower.starts_with("br-")
        || lower.starts_with("fr-")
        || lower.starts_with("nfr-")
        || lower.starts_with("us-")
        || lower.starts_with("vr-")
    {
        return BlockKind::RuleOrCondition;
    }
    BlockKind::Prose
}

struct AtomicUnit {
    start_line: usize,
    end_line: usize,
    text: String,
    parent_section: String,
    is_table: bool,
    table_header: Option<String>,
    keep_together: bool,
}

/// Chunk a BA report, user story document, or general UTF-8 report into structure-aware,
/// token-bounded chunks with overlap on long sections.
pub fn chunk_document(name: &str, text: &str) -> Vec<StructuredChunk> {
    let doc_version = extract_document_version(text);
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }

    let units = build_atomic_units(&lines);
    let mut raw_chunks: Vec<(usize, usize, String, String)> = Vec::new();

    let mut current_text = String::new();
    let mut current_start = 1usize;
    let mut current_end = 1usize;
    let mut current_section = String::new();

    let flush = |buf: &mut String,
                 start: usize,
                 end: usize,
                 section: &str,
                 out: &mut Vec<(usize, usize, String, String)>| {
        let trimmed = buf.trim();
        if !trimmed.is_empty() {
            out.push((start, end, trimmed.to_string(), section.to_string()));
        }
        buf.clear();
    };

    for unit in units {
        let unit_tokens = estimate_tokens(&unit.text);
        // If a single atomic unit exceeds MAX_CHUNK_TOKENS, split it safely with overlap.
        if unit_tokens > MAX_CHUNK_TOKENS || unit.text.len() > MAX_CHUNK_BYTES {
            flush(
                &mut current_text,
                current_start,
                current_end,
                &current_section,
                &mut raw_chunks,
            );
            split_oversized_unit(&unit, &mut raw_chunks);
            current_start = unit.end_line + 1;
            current_end = unit.end_line;
            current_section = unit.parent_section;
            continue;
        }

        let section_changed = !current_section.is_empty()
            && current_section != unit.parent_section
            && !current_text.trim().is_empty();
        let combined_tokens = if current_text.is_empty() {
            unit_tokens
        } else {
            estimate_tokens(&current_text) + unit_tokens + 2
        };
        let combined_bytes = current_text.len() + unit.text.len() + 2;

        // Avoid splitting acceptance criteria or rules unnecessarily: if adding it stays under
        // MAX_CHUNK_TOKENS and <= TARGET_CHUNK_TOKENS + 150, keep it together; otherwise flush first.
        let soft_limit = if unit.keep_together {
            TARGET_CHUNK_TOKENS + 150
        } else {
            TARGET_CHUNK_TOKENS
        };

        if !current_text.trim().is_empty()
            && (section_changed
                || combined_tokens > soft_limit
                || combined_tokens > MAX_CHUNK_TOKENS
                || combined_bytes > MAX_CHUNK_BYTES)
        {
            let prev_text = current_text.clone();
            let prev_section = current_section.clone();
            flush(
                &mut current_text,
                current_start,
                current_end,
                &current_section,
                &mut raw_chunks,
            );
            // Carry overlap when continuing within the same section.
            if !section_changed && prev_section == unit.parent_section {
                let overlap = tail_overlap(&prev_text, OVERLAP_TOKENS);
                if !overlap.is_empty()
                    && estimate_tokens(&overlap) + unit_tokens <= MAX_CHUNK_TOKENS
                {
                    current_text.push_str(&overlap);
                    if !current_text.ends_with('\n') {
                        current_text.push('\n');
                    }
                }
            }
            if unit.is_table
                && let Some(hdr) = &unit.table_header
                && !unit.text.starts_with(hdr)
            {
                current_text.push_str(hdr);
                current_text.push('\n');
            }
            current_start = unit.start_line;
        } else if current_text.is_empty() {
            current_start = unit.start_line;
        }

        if !current_text.is_empty() && !current_text.ends_with('\n') {
            current_text.push('\n');
        }
        current_text.push_str(&unit.text);
        current_end = unit.end_line;
        current_section = unit.parent_section;
    }

    flush(
        &mut current_text,
        current_start,
        current_end,
        &current_section,
        &mut raw_chunks,
    );

    let line_pages = compute_line_pages(&lines);

    raw_chunks
        .into_iter()
        .enumerate()
        .map(|(ordinal, (start_line, end_line, body, parent_section))| {
            let full_text = if parent_section.is_empty()
                || body.lines().next().is_some_and(|first| {
                    parent_section.ends_with(first.trim_start_matches('#').trim())
                }) {
                body
            } else {
                format!("[Section: {parent_section}]\n{body}")
            };
            let requirement_ids = extract_requirement_ids(&full_text);
            let token_estimate = estimate_tokens(&full_text);
            let mut hasher = Sha256::new();
            hasher.update(parent_section.as_bytes());
            hasher.update(b"\n");
            hasher.update(full_text.as_bytes());
            let chunk_hash = format!("{:x}", hasher.finalize());
            let page_slice =
                &line_pages[start_line.saturating_sub(1)..end_line.min(line_pages.len())];
            let start_page = page_slice.iter().flatten().copied().next();
            let end_page = page_slice.iter().rev().flatten().copied().next();
            let source_ref = match (start_page, end_page) {
                (Some(sp), Some(ep)) if sp == ep => {
                    format!("{name} p.{sp}:{start_line}-{end_line}")
                }
                (Some(sp), Some(ep)) => format!("{name} p.{sp}-{ep}:{start_line}-{end_line}"),
                (Some(sp), None) => format!("{name} p.{sp}:{start_line}-{end_line}"),
                _ => format!("{name}:{start_line}-{end_line}"),
            };
            StructuredChunk {
                ordinal,
                start_line,
                end_line,
                text: full_text,
                chunk_hash,
                parent_section,
                requirement_ids,
                source_ref,
                doc_version_label: doc_version.clone(),
                token_estimate,
            }
        })
        .collect()
}

fn compute_line_pages(lines: &[&str]) -> Vec<Option<usize>> {
    let mut current: Option<usize> = None;
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("[Page ")
            && let Some(num_str) = rest.strip_suffix(']')
            && let Ok(page) = num_str.trim().parse::<usize>()
        {
            current = Some(page);
        }
        out.push(current);
    }
    out
}

fn build_atomic_units(lines: &[&str]) -> Vec<AtomicUnit> {
    let mut heading_stack: Vec<(usize, String)> = Vec::new();
    let mut units = Vec::new();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        let kind = classify_line(line);
        match kind {
            BlockKind::Blank => {
                i += 1;
            }
            BlockKind::Heading(level) => {
                let title = line.trim().trim_start_matches('#').trim().to_string();
                while heading_stack.last().is_some_and(|(l, _)| *l >= level) {
                    heading_stack.pop();
                }
                heading_stack.push((level, title));
                let section = format_section(&heading_stack);
                units.push(AtomicUnit {
                    start_line: i + 1,
                    end_line: i + 1,
                    text: line.trim().to_string(),
                    parent_section: section,
                    is_table: false,
                    table_header: None,
                    keep_together: true,
                });
                i += 1;
            }
            BlockKind::TableRow => {
                let section = format_section(&heading_stack);
                let start = i + 1;
                let mut rows = Vec::new();
                while i < lines.len() && classify_line(lines[i]) == BlockKind::TableRow {
                    rows.push(lines[i]);
                    i += 1;
                }
                let table_header = if rows.len() >= 2 && rows[1].contains("---") {
                    Some(format!("{}\n{}", rows[0], rows[1]))
                } else {
                    None
                };
                // Group table rows in batches that fit TARGET_CHUNK_TOKENS so large tables split cleanly with headers.
                let mut batch = String::new();
                let mut batch_start = start;
                for (offset, row) in rows.iter().enumerate() {
                    let row_line = start + offset;
                    let candidate_tokens = estimate_tokens(&batch) + estimate_tokens(row) + 1;
                    if !batch.is_empty()
                        && (candidate_tokens > TARGET_CHUNK_TOKENS
                            || batch.len() + row.len() + 1 > MAX_CHUNK_BYTES)
                    {
                        units.push(AtomicUnit {
                            start_line: batch_start,
                            end_line: row_line - 1,
                            text: batch.trim_end().to_string(),
                            parent_section: section.clone(),
                            is_table: true,
                            table_header: table_header.clone(),
                            keep_together: false,
                        });
                        batch.clear();
                        if let Some(hdr) = &table_header {
                            batch.push_str(hdr);
                            batch.push('\n');
                        }
                        batch_start = row_line;
                    }
                    batch.push_str(row);
                    batch.push('\n');
                }
                if !batch.trim().is_empty() {
                    units.push(AtomicUnit {
                        start_line: batch_start,
                        end_line: start + rows.len() - 1,
                        text: batch.trim_end().to_string(),
                        parent_section: section,
                        is_table: true,
                        table_header,
                        keep_together: false,
                    });
                }
            }
            BlockKind::AcceptanceCriteria | BlockKind::RuleOrCondition => {
                let section = format_section(&heading_stack);
                let start = i + 1;
                let mut block = String::from(line);
                i += 1;
                while i < lines.len() {
                    let next = lines[i];
                    let next_kind = classify_line(next);
                    if matches!(
                        next_kind,
                        BlockKind::Blank | BlockKind::Heading(_) | BlockKind::TableRow
                    ) {
                        break;
                    }
                    // Stop if a new top-level rule/story starts.
                    if matches!(next_kind, BlockKind::RuleOrCondition)
                        && !next.trim().to_ascii_lowercase().starts_with("and ")
                        && (next.trim().starts_with("BR-")
                            || next.trim().starts_with("FR-")
                            || next.trim().starts_with("NFR-")
                            || next.trim().starts_with("US-"))
                    {
                        break;
                    }
                    block.push('\n');
                    block.push_str(next);
                    i += 1;
                }
                units.push(AtomicUnit {
                    start_line: start,
                    end_line: i,
                    text: block,
                    parent_section: section,
                    is_table: false,
                    table_header: None,
                    keep_together: true,
                });
            }
            BlockKind::Prose => {
                let section = format_section(&heading_stack);
                let start = i + 1;
                let mut para = String::from(line);
                i += 1;
                while i < lines.len() {
                    let next_kind = classify_line(lines[i]);
                    if next_kind != BlockKind::Prose {
                        break;
                    }
                    para.push('\n');
                    para.push_str(lines[i]);
                    i += 1;
                }
                units.push(AtomicUnit {
                    start_line: start,
                    end_line: i,
                    text: para,
                    parent_section: section,
                    is_table: false,
                    table_header: None,
                    keep_together: false,
                });
            }
        }
    }

    units
}

fn format_section(stack: &[(usize, String)]) -> String {
    stack
        .iter()
        .map(|(_, title)| title.as_str())
        .collect::<Vec<_>>()
        .join(" > ")
}

fn tail_overlap(text: &str, overlap_tokens: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut kept = Vec::new();
    let mut tokens = 0usize;
    for line in lines.iter().rev() {
        let t = estimate_tokens(line);
        if tokens > 0 && tokens + t > overlap_tokens {
            break;
        }
        kept.push(*line);
        tokens += t;
        if tokens >= overlap_tokens {
            break;
        }
    }
    kept.reverse();
    let joined = kept.join("\n");
    if estimate_tokens(&joined) <= overlap_tokens * 2 {
        return joined;
    }
    // Single very long line: take trailing words up to overlap_tokens.
    let words: Vec<&str> = text.split_whitespace().collect();
    let take_words = (overlap_tokens * 3 / 4).max(12).min(words.len());
    words[words.len() - take_words..].join(" ")
}

fn split_oversized_unit(unit: &AtomicUnit, out: &mut Vec<(usize, usize, String, String)>) {
    let mut current = String::new();
    let mut line_no = unit.start_line;
    let mut chunk_start = unit.start_line;

    for line in unit.text.lines() {
        if estimate_tokens(line) > TARGET_CHUNK_TOKENS || line.len() > MAX_CHUNK_BYTES {
            if !current.trim().is_empty() {
                out.push((
                    chunk_start,
                    line_no.saturating_sub(1).max(chunk_start),
                    current.trim().to_string(),
                    unit.parent_section.clone(),
                ));
                current.clear();
            }
            split_long_line(line, line_no, &unit.parent_section, out);
            chunk_start = line_no + 1;
            line_no += 1;
            continue;
        }
        let next_tokens = estimate_tokens(&current) + estimate_tokens(line) + 1;
        if !current.is_empty()
            && (next_tokens > TARGET_CHUNK_TOKENS
                || current.len() + line.len() + 1 > MAX_CHUNK_BYTES)
        {
            let overlap = tail_overlap(&current, OVERLAP_TOKENS);
            out.push((
                chunk_start,
                line_no.saturating_sub(1).max(chunk_start),
                current.trim().to_string(),
                unit.parent_section.clone(),
            ));
            current.clear();
            if !overlap.is_empty() {
                current.push_str(&overlap);
                current.push('\n');
            }
            chunk_start = line_no;
        }
        if !current.is_empty() && !current.ends_with('\n') {
            current.push('\n');
        }
        current.push_str(line);
        line_no += 1;
    }
    if !current.trim().is_empty() {
        out.push((
            chunk_start,
            unit.end_line.max(chunk_start),
            current.trim().to_string(),
            unit.parent_section.clone(),
        ));
    }
}

fn split_long_line(
    line: &str,
    line_no: usize,
    section: &str,
    out: &mut Vec<(usize, usize, String, String)>,
) {
    let mut start = 0usize;
    let max_bytes = MAX_CHUNK_BYTES.min(TARGET_CHUNK_TOKENS * 3);
    while start < line.len() {
        let mut end = (start + max_bytes).min(line.len());
        while end > start && !line.is_char_boundary(end) {
            end -= 1;
        }
        if end < line.len()
            && let Some(space) = line[start..end].rfind(char::is_whitespace)
            && space > max_bytes / 3
        {
            end = start + space;
        }
        let slice = line[start..end].trim();
        if !slice.is_empty() {
            out.push((line_no, line_no, slice.to_string(), section.to_string()));
        }
        if end >= line.len() {
            break;
        }
        // Step back slightly for overlap if safe on char boundary.
        let overlap_bytes = (OVERLAP_TOKENS * 3).min(end - start);
        let mut next_start = end.saturating_sub(overlap_bytes / 2);
        while next_start < end && !line.is_char_boundary(next_start) {
            next_start += 1;
        }
        start = if next_start > start { next_start } else { end };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_headings_acceptance_criteria_tables_and_ids() {
        let doc = "\
Version: 2.4
# 1. Checkout & Refund
## 1.1 Refund Policy
BR-101: Refunds within 14 days require manager approval.
Acceptance Criteria:
Given an order paid 10 days ago
When the customer requests a refund
Then status becomes PENDING_APPROVAL and invokes process_refund_request.

| Tier | Window | Fee |
| --- | --- | --- |
| Standard | 14 days | 0% |
| Express | 7 days | 5% |
";
        let chunks = chunk_document("ba.md", doc);
        assert!(!chunks.is_empty());
        assert_eq!(chunks[0].doc_version_label.as_deref(), Some("2.4"));
        assert!(chunks.iter().all(|c| c.token_estimate <= MAX_CHUNK_TOKENS));
        let all_ids: Vec<&str> = chunks
            .iter()
            .flat_map(|c| c.requirement_ids.iter().map(String::as_str))
            .collect();
        assert!(all_ids.contains(&"BR-101"));
        assert!(all_ids.contains(&"PENDING_APPROVAL"));
        assert!(
            chunks
                .iter()
                .any(|c| c.parent_section.contains("1.1 Refund Policy"))
        );
        assert!(
            chunks
                .iter()
                .any(|c| c.text.contains("| Tier | Window | Fee |"))
        );
    }

    #[test]
    fn splits_long_sections_without_exceeding_gemini_input_limit() {
        let mut doc = String::from("# 2. Large Specification\n");
        for i in 0..80 {
            doc.push_str(&format!(
                "FR-{i:03}: The system must validate field_{i} against policy_rule_{i} and return HTTP_422 when invalid.\n"
            ));
        }
        let chunks = chunk_document("large-ba.md", &doc);
        assert!(chunks.len() >= 3);
        for chunk in &chunks {
            assert!(
                chunk.token_estimate <= MAX_CHUNK_TOKENS,
                "chunk {} exceeded limit: {}",
                chunk.ordinal,
                chunk.token_estimate
            );
            assert!(chunk.text.len() <= MAX_CHUNK_BYTES);
            assert!(!chunk.chunk_hash.is_empty());
        }
    }
}
