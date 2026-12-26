//! Native PDF text/table extraction and import quality reporting.

mod ruled_tables;

use super::chunker::StructuredChunk;
use pdf_oxide::{
    PdfDocument,
    layout::{FontWeight, TextSpan},
    structure::table_extractor::Table,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_PDF_BYTES: usize = 32 * 1024 * 1024;
const MAX_PAGES: usize = 500;

#[derive(Debug, Clone, Deserialize)]
pub struct ExtractedPdf {
    pub pages_detected: usize,
    pub pages_extracted: usize,
    pub pages_requiring_review: Vec<usize>,
    pub scanned_pages: Vec<usize>,
    pub unreadable_pages: Vec<usize>,
    pub tables_detected: usize,
    pub headers_footers_deduplicated: usize,
    pub warnings: Vec<String>,
    pub markdown: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportQualityReport {
    pub document_name: String,
    pub source_sha256: String,
    pub duplicate_detected: bool,
    pub pages_detected: usize,
    pub pages_extracted: usize,
    pub pages_requiring_review: usize,
    pub scanned_pages: Vec<usize>,
    pub unreadable_pages: Vec<usize>,
    pub business_requirements: usize,
    pub user_stories: usize,
    pub acceptance_criteria: usize,
    pub tables: usize,
    pub conflicting_requirements: usize,
    pub unmapped_sections: usize,
    pub headers_footers_deduplicated: usize,
    pub import_status: String,
    pub warnings: Vec<String>,
}

struct ReadablePage {
    spans: Vec<TextSpan>,
    tables: Vec<Table>,
    bottom: f32,
    top: f32,
    images: usize,
}

/// Extract structured Markdown, page markers, tables, and page-level warnings from raw PDF bytes.
pub fn extract_pdf_bytes(pdf_bytes: &[u8]) -> Result<ExtractedPdf, String> {
    if pdf_bytes.is_empty() || pdf_bytes.len() > MAX_PDF_BYTES {
        return Err("Provide a PDF file between 1 byte and 32 MiB.".into());
    }
    if !pdf_bytes.starts_with(b"%PDF-") {
        return Err("File does not have a valid %PDF- header.".into());
    }
    let document = PdfDocument::from_bytes(pdf_bytes.to_vec())
        .map_err(|error| format!("Unable to open PDF: {error}"))?;
    if document.is_encrypted() {
        return Err("Encrypted PDFs must be unlocked before import.".into());
    }
    let pages_detected = document.page_count().map_err(|error| error.to_string())?;
    if !(1..=MAX_PAGES).contains(&pages_detected) {
        return Err(format!(
            "PDF must contain 1 to {MAX_PAGES} pages (found {pages_detected})."
        ));
    }
    let mut report = ExtractedPdf {
        pages_detected,
        pages_extracted: 0,
        pages_requiring_review: Vec::new(),
        scanned_pages: Vec::new(),
        unreadable_pages: Vec::new(),
        tables_detected: 0,
        headers_footers_deduplicated: 0,
        warnings: Vec::new(),
        markdown: String::new(),
    };
    let mut pages = Vec::with_capacity(pages_detected);
    let mut font_sizes = Vec::new();
    let mut margin_counts = BTreeMap::new();
    for index in 0..pages_detected {
        let page = read_page(&document, index);
        if let Ok(page) = &page {
            let mut margins = BTreeSet::new();
            for span in &page.spans {
                if span.font_size.is_finite() && span.font_size > 0.0 {
                    font_sizes.push(span.font_size);
                }
                if page.in_margin(span) && !span.text.trim().is_empty() {
                    margins.insert(margin_key(&span.text));
                }
            }
            for margin in margins {
                *margin_counts.entry(margin).or_insert(0usize) += 1;
            }
        }
        pages.push(page);
    }
    font_sizes.sort_by(f32::total_cmp);
    let middle = font_sizes.len() / 2;
    let median = match font_sizes.as_slice() {
        [] => 11.0,
        sizes if sizes.len() % 2 == 0 => (sizes[middle - 1] + sizes[middle]) / 2.0,
        sizes => sizes[middle],
    };
    let repeated: BTreeSet<_> = margin_counts
        .into_iter()
        .filter(|(_, count)| *count >= 2 && *count * 2 >= pages_detected)
        .map(|(key, _)| key)
        .collect();
    report.headers_footers_deduplicated = repeated.len();
    let mut continues = false;
    let mut sections = Vec::new();
    for (index, page) in pages.into_iter().enumerate() {
        let number = index + 1;
        let page = match page {
            Ok(page) => page,
            Err(error) => {
                report.unreadable_pages.push(number);
                report.pages_requiring_review.push(number);
                report
                    .warnings
                    .push(format!("Page {number} could not be read: {error}"));
                continues = false;
                continue;
            }
        };
        let text_chars = page
            .spans
            .iter()
            .flat_map(|span| span.text.chars())
            .filter(|c| !c.is_whitespace())
            .count();
        if text_chars < 20 && page.images > 0 {
            report.scanned_pages.push(number);
            report.pages_requiring_review.push(number);
            report.warnings.push(format!(
                "Page {number} appears to be scanned or image-only ({} image(s), {text_chars} text chars); OCR is required.",
                page.images
            ));
            continues = false;
            continue;
        }
        report.pages_extracted += 1;
        let mut prose: Vec<_> = page
            .spans
            .iter()
            .filter(|span| !page.in_margin(span) || !repeated.contains(&margin_key(&span.text)))
            .filter(|span| !page.tables.iter().any(|table| span_in_table(span, table)))
            .filter_map(|span| {
                let text = span.text.trim();
                if text.is_empty() {
                    return None;
                }
                let heading = text.chars().count() <= 120
                    && !text.starts_with('#')
                    && (span.font_size >= median * 1.28
                        || (span.font_size >= median * 1.12
                            && span.font_weight == FontWeight::Bold));
                Some(if heading {
                    let prefix = if span.font_size >= median * 1.35 {
                        "##"
                    } else {
                        "###"
                    };
                    format!("{prefix} {text}")
                } else {
                    text.to_owned()
                })
            })
            .collect();
        if continues
            && let Some(first) = prose.first_mut()
            && first.chars().next().is_some_and(char::is_lowercase)
        {
            *first = format!("(continued from page {index}) {first}");
        }
        continues = prose.last().is_some_and(|line| {
            !line.starts_with(['#', '|']) && !line.ends_with(['.', '!', '?', ':', ';'])
        });
        let mut section = format!("<!-- Page {number} -->\n[Page {number}]");
        for line in prose {
            section.push('\n');
            section.push_str(&line);
        }
        for table in page.tables {
            if let Some(markdown) = markdown_table(&table) {
                report.tables_detected += 1;
                section.push_str("\n\n");
                section.push_str(&markdown);
            }
        }
        sections.push(section);
    }
    report.markdown = sections.join("\n\n");
    Ok(report)
}

fn read_page(document: &PdfDocument, index: usize) -> pdf_oxide::error::Result<ReadablePage> {
    let (_, bottom, _, top) = document.get_page_visible_box(index)?;
    let spans = document.extract_spans(index)?;
    let images = document.page_image_handles(index)?.len();
    let mut tables = document.extract_tables(index).unwrap_or_default();
    if tables.is_empty()
        && let Ok(paths) = document.extract_paths(index)
    {
        tables = ruled_tables::extract(&spans, &paths);
    }
    Ok(ReadablePage {
        spans,
        tables,
        bottom,
        top,
        images,
    })
}

impl ReadablePage {
    fn in_margin(&self, span: &TextSpan) -> bool {
        let margin = (self.top - self.bottom) * 0.10;
        span.bbox.y <= self.bottom + margin || span.bbox.y + span.bbox.height >= self.top - margin
    }
}

fn margin_key(text: &str) -> String {
    text.split_whitespace()
        .map(|word| {
            let mut normalized = String::new();
            let mut in_number = false;
            for character in word.chars() {
                if character.is_ascii_digit() {
                    if !in_number {
                        normalized.push('#');
                    }
                    in_number = true;
                } else {
                    normalized.extend(character.to_lowercase());
                    in_number = false;
                }
            }
            normalized
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn span_in_table(span: &TextSpan, table: &Table) -> bool {
    let Some(table) = table.bbox else {
        return false;
    };
    let span = span.bbox;
    let width = (span.x + span.width).min(table.x + table.width) - span.x.max(table.x);
    let height = (span.y + span.height).min(table.y + table.height) - span.y.max(table.y);
    width.max(0.0) * height.max(0.0) > 0.35 * (span.width * span.height).max(1.0)
}

fn markdown_table(table: &Table) -> Option<String> {
    let width = table.rows.iter().map(|row| row.cells.len()).max()?;
    if width == 0 {
        return None;
    }
    let mut lines = Vec::with_capacity(table.rows.len() + 1);
    for (index, row) in table.rows.iter().enumerate() {
        let cells: Vec<_> = (0..width)
            .map(|column| {
                row.cells
                    .get(column)
                    .map(|cell| {
                        cell.text
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .replace('|', "\\|")
                    })
                    .unwrap_or_default()
            })
            .collect();
        lines.push(format!("| {} |", cells.join(" | ")));
        if index == 0 {
            lines.push(format!("| {} |", vec!["---"; width].join(" | ")));
        }
    }
    Some(lines.join("\n"))
}

pub fn build_import_quality_report(
    document_name: &str,
    source_sha256: &str,
    duplicate_detected: bool,
    extracted: Option<&ExtractedPdf>,
    chunks: &[StructuredChunk],
    conflicting_requirements: usize,
) -> ImportQualityReport {
    let mut br_ids = BTreeSet::new();
    let mut us_ids = BTreeSet::new();
    let mut ac_ids = BTreeSet::new();
    let mut ac_lines = 0usize;
    let mut table_blocks = 0usize;
    let mut section_stats: BTreeMap<String, (usize, bool)> = BTreeMap::new();

    for chunk in chunks {
        let mut chunk_has_ac = false;
        let mut in_table = false;
        for line in chunk.text.lines() {
            let trimmed = line.trim();
            let lower = trimmed.to_ascii_lowercase();
            if trimmed.starts_with('|') && trimmed.contains('|') {
                if !in_table {
                    table_blocks += 1;
                    in_table = true;
                }
            } else {
                in_table = false;
            }
            if lower.contains("acceptance criteria")
                || lower.starts_with("ac:")
                || lower.starts_with("- ac-")
                || (lower.contains("given ") && lower.contains("when ") && lower.contains("then "))
            {
                ac_lines += 1;
                chunk_has_ac = true;
            }
        }
        for id in &chunk.requirement_ids {
            let upper = id.to_ascii_uppercase();
            if upper.starts_with("US-") || upper.starts_with("STORY-") || upper.starts_with("JIRA-")
            {
                us_ids.insert(upper);
            } else if upper.starts_with("AC-") {
                ac_ids.insert(upper);
                chunk_has_ac = true;
            } else if upper.starts_with("BR-")
                || upper.starts_with("FR-")
                || upper.starts_with("NFR-")
                || upper.starts_with("RULE-")
                || upper.starts_with("VR-")
                || upper.starts_with("REQ-")
            {
                br_ids.insert(upper);
            }
        }
        if !chunk.parent_section.trim().is_empty() {
            let entry = section_stats
                .entry(chunk.parent_section.clone())
                .or_insert((0, false));
            entry.0 += chunk.requirement_ids.len();
            entry.1 |= chunk_has_ac;
        }
    }

    let unmapped_sections = section_stats
        .values()
        .filter(|(req_count, has_ac)| *req_count == 0 && !*has_ac)
        .count();

    let (
        pages_detected,
        pages_extracted,
        pages_requiring_review,
        scanned_pages,
        unreadable_pages,
        tables,
        headers_footers_deduplicated,
        warnings,
    ) = if let Some(pdf) = extracted {
        (
            pdf.pages_detected,
            pdf.pages_extracted,
            pdf.pages_requiring_review.len(),
            pdf.scanned_pages.clone(),
            pdf.unreadable_pages.clone(),
            pdf.tables_detected.max(table_blocks),
            pdf.headers_footers_deduplicated,
            pdf.warnings.clone(),
        )
    } else {
        (1, 1, 0, Vec::new(), Vec::new(), table_blocks, 0, Vec::new())
    };

    let import_status = if pages_requiring_review > 0 || !unreadable_pages.is_empty() {
        "Partial — review required".to_string()
    } else {
        "Complete".to_string()
    };

    ImportQualityReport {
        document_name: document_name.to_string(),
        source_sha256: source_sha256.to_string(),
        duplicate_detected,
        pages_detected,
        pages_extracted,
        pages_requiring_review,
        scanned_pages,
        unreadable_pages,
        business_requirements: br_ids.len(),
        user_stories: us_ids.len(),
        acceptance_criteria: ac_ids.len().max(ac_lines),
        tables,
        conflicting_requirements,
        unmapped_sections,
        headers_footers_deduplicated,
        import_status,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::report_knowledge::chunker::chunk_document;

    #[test]
    fn release_pdf_preserves_all_story_pages_and_table_cells() {
        let bytes = include_bytes!("../../../fixtures/pdf/release-requirements.pdf");
        let report = extract_pdf_bytes(bytes).expect("extract 65-page release fixture");
        assert_eq!(report.pages_detected, 65);
        assert_eq!(report.pages_extracted, 64);
        assert_eq!(report.scanned_pages, [42]);
        assert_eq!(report.pages_requiring_review, [42]);
        assert!(report.unreadable_pages.is_empty());
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("Page 42 appears to be scanned or image-only"))
        );
        assert!(report.headers_footers_deduplicated >= 2);
        assert!(
            !report
                .markdown
                .contains("QA Forge Synthetic BA Specification")
        );
        assert!(!report.markdown.contains("[Page 42]"));
        let sections: BTreeMap<_, _> = report
            .markdown
            .split("<!-- Page ")
            .skip(1)
            .map(|section| {
                let (number, text) = section
                    .split_once(" -->")
                    .expect("page marker is terminated");
                (
                    number
                        .parse::<usize>()
                        .expect("page marker contains a number"),
                    text,
                )
            })
            .collect();
        let mut story = 1;
        for page in (1..=65).filter(|page| *page != 42) {
            let section = sections.get(&page).expect("text page is retained");
            assert!(section.contains(&format!("[Page {page}]")));
            for _ in 0..if page <= 36 { 2 } else { 1 } {
                let id = format!("STORY-{story:03}:");
                assert!(
                    section.contains(&id),
                    "{id} must stay on page {page}: {section}"
                );
                story += 1;
            }
        }
        assert_eq!(story, 101);
        assert!(report.tables_detected >= 1);
        assert!(sections[&2].contains("| Story Range | Component | Verification Gate |"));
        assert!(
            sections[&2].contains("| STORY-001..050 | Core Extractor | Coverage & Provenance |")
        );
    }

    #[test]
    fn extracts_native_pdf_with_pages_tables_headers_and_quality_report() {
        let pdf_bytes = include_bytes!("../../../fixtures/pdf/requirements.pdf");
        let extracted = extract_pdf_bytes(pdf_bytes).expect("extract native PDF");
        assert_eq!(extracted.pages_detected, 4);
        assert_eq!(extracted.pages_extracted, 4);
        assert!(extracted.pages_requiring_review.is_empty());
        assert!(extracted.headers_footers_deduplicated >= 1);
        assert!(extracted.markdown.contains("[Page 1]"));
        assert!(extracted.markdown.contains("[Page 4]"));
        assert!(extracted.markdown.contains("continued from page 3"));

        let chunks = chunk_document("Sales_BRD.pdf", &extracted.markdown);
        assert!(!chunks.is_empty());
        assert!(chunks.iter().any(|c| c.source_ref.contains("p.1")));
        assert!(
            chunks
                .iter()
                .any(|c| c.requirement_ids.contains(&"BR-ORD-014".to_string()))
        );

        let quality = build_import_quality_report(
            "Sales_BRD.pdf",
            "abc123",
            false,
            Some(&extracted),
            &chunks,
            0,
        );
        assert_eq!(quality.import_status, "Complete");
        assert_eq!(quality.pages_detected, 4);
        assert_eq!(quality.pages_extracted, 4);
        assert!(quality.business_requirements >= 1);
        assert!(quality.user_stories >= 1);
        assert!(quality.acceptance_criteria >= 1);
    }

    #[test]
    fn flags_scanned_image_only_page_as_partial_review_required() {
        let pdf_bytes = include_bytes!("../../../fixtures/pdf/review-required.pdf");
        let extracted = extract_pdf_bytes(pdf_bytes).expect("extract mixed PDF");
        assert_eq!(extracted.pages_detected, 2);
        assert_eq!(extracted.pages_extracted, 1);
        assert_eq!(extracted.scanned_pages, vec![2]);
        assert_eq!(extracted.pages_requiring_review, vec![2]);
        assert!(!extracted.warnings.is_empty());

        let chunks = chunk_document("Mixed.pdf", &extracted.markdown);
        let quality =
            build_import_quality_report("Mixed.pdf", "def456", false, Some(&extracted), &chunks, 0);
        assert_eq!(quality.import_status, "Partial — review required");
        assert_eq!(quality.pages_requiring_review, 1);
    }
}
