use super::{MANIFEST, Mode, Run, SUBJECT};
use crate::{
    policy,
    types::{AggregateStatus, OutcomeStatus, TestOutcome},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize, Serialize)]
pub(super) struct Pdf {
    pub(super) pages: Vec<Page>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Page {
    pub(super) number: usize,
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) lines: Vec<Line>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Line {
    pub(super) text: String,
    pub(super) visible: bool,
}

pub(super) fn expected_pages(mode: Mode) -> Option<usize> {
    match mode {
        Mode::Alternative => None,
        Mode::Range | Mode::Boundary11 | Mode::Boundary12 => Some(1),
        Mode::Boundary13 => Some(2),
        _ => Some(4),
    }
}

fn rows(mode: Mode) -> Vec<String> {
    let all: Vec<_> = MANIFEST
        .lines()
        .skip(1)
        .map(|row| row.replace(',', " "))
        .collect();
    match mode {
        Mode::Range => all[12..24].to_vec(),
        Mode::Boundary11 => all[..11].to_vec(),
        Mode::Boundary12 => all[..12].to_vec(),
        Mode::Boundary13 => all[..13].to_vec(),
        _ => all,
    }
}

fn row_id(row: &str) -> &str {
    row.split_ascii_whitespace().next().unwrap_or_default()
}

fn canonical_row(text: &str) -> Option<String> {
    let id = row_id(text);
    (id.len() == 4 && id.starts_with('L') && id[1..].bytes().all(|ch| ch.is_ascii_digit()))
        .then(|| text.split_ascii_whitespace().collect::<Vec<_>>().join(" "))
}

pub(super) fn verify(report: &mut Run, pdf: Pdf) {
    let expected = rows(report.mode);
    let count = pdf.pages.len();
    report.actual_pages = Some(count);
    if let Some(pages) = report.expected_pages {
        report.check("page_count", json!(pages), json!(count), pages == count);
    }
    let expected_identity = [
        format!("INVOICE {SUBJECT}"),
        format!("TRANSACTION {}", report.scope.transaction),
        format!("BUILD {}", report.scope.build),
    ];
    let mut extracted = Vec::new();
    let mut identity_failures = Vec::new();
    let mut unreadable = Vec::new();
    let mut totals = Vec::new();
    let mut wrong_size = Vec::new();
    let per_page = if report.mode == Mode::Alternative {
        8
    } else {
        12
    };
    for (index, page) in pdf.pages.iter().enumerate() {
        if page.number != index + 1 {
            identity_failures.push(format!("Unexpected page index {}", page.number));
        }
        if report.mode != Mode::Alternative
            && ((page.width - 595.28).abs() > 3. || (page.height - 841.89).abs() > 3.)
        {
            wrong_size.push(json!([page.number, page.width, page.height]));
        }
        for marker in &expected_identity {
            if page
                .lines
                .iter()
                .filter(|line| line.text == *marker && line.visible)
                .count()
                != 1
            {
                identity_failures.push(format!(
                    "Page {} lacks its readable {} marker",
                    page.number,
                    row_id(marker)
                ));
            }
        }
        let mut diff = super::PageDifference {
            page: page.number,
            expected: expected
                .iter()
                .skip(index * per_page)
                .take(per_page)
                .cloned()
                .collect(),
            actual: Vec::new(),
            unreadable: Vec::new(),
            actual_total: Vec::new(),
        };
        for line in &page.lines {
            if let Some(row) = canonical_row(&line.text) {
                if !line.visible {
                    diff.unreadable.push(row.clone());
                }
                diff.actual.push(row);
            } else if line.text.starts_with("TOTAL ") {
                if !line.visible {
                    diff.unreadable.push(line.text.clone());
                }
                diff.actual_total.push(line.text.clone());
                totals.push((page.number, line.text.clone(), line.visible));
            }
        }
        unreadable.extend(
            diff.unreadable
                .iter()
                .map(|line| json!([page.number, line])),
        );
        extracted.extend(diff.actual.iter().cloned());
        report.pages.push(diff);
    }
    if report.mode != Mode::Alternative {
        report.check(
            "a4_portrait",
            json!(true),
            json!(wrong_size),
            wrong_size.is_empty(),
        );
    }
    for (index, rows) in expected.chunks(per_page).enumerate().skip(count) {
        report.pages.push(super::PageDifference {
            page: index + 1,
            expected: rows.to_vec(),
            actual: Vec::new(),
            unreadable: Vec::new(),
            actual_total: Vec::new(),
        });
    }
    let mut occurrences = BTreeMap::new();
    for row in &extracted {
        *occurrences.entry(row_id(row)).or_insert(0) += 1;
    }
    report.missing = expected
        .iter()
        .map(|r| row_id(r))
        .filter(|id| !occurrences.contains_key(id))
        .map(str::to_string)
        .collect();
    report.duplicate = occurrences
        .into_iter()
        .filter(|(_, n)| *n > 1)
        .map(|(id, _)| id.to_string())
        .collect();
    report.check(
        "printed_identity",
        json!(expected_identity),
        json!(identity_failures),
        identity_failures.is_empty(),
    );
    report.check(
        "ordered_lines_and_amounts",
        json!(expected),
        json!(extracted),
        expected == extracted,
    );
    if report.mode != Mode::Alternative {
        let mismatched: Vec<_> = report
            .pages
            .iter()
            .filter(|page| page.expected != page.actual)
            .map(|page| page.page)
            .collect();
        report.check(
            "fixed_profile_page_rows",
            json!([]),
            json!(mismatched),
            mismatched.is_empty(),
        );
    }
    report.check(
        "visible_lines_and_total",
        json!([]),
        json!(unreadable),
        unreadable.is_empty(),
    );
    let amount: u32 = expected
        .iter()
        .map(|row| {
            row.split_ascii_whitespace()
                .last()
                .unwrap()
                .parse::<u32>()
                .unwrap()
        })
        .sum();
    let final_amount = format!("TOTAL USD {amount}");
    let (expected_total, total_ok) = if report.mode == Mode::Range {
        (Value::Null, totals.is_empty())
    } else {
        (
            json!(final_amount),
            totals.as_slice() == [(count, final_amount, true)],
        )
    };
    report.check(
        "visible_final_total",
        expected_total,
        json!(totals),
        total_ok,
    );
    report.status = match policy::evaluate_aggregate_status(
        &report
            .assertions
            .iter()
            .map(|assertion| TestOutcome {
                name: assertion.name.clone(),
                required: true,
                status: assertion.status,
            })
            .collect::<Vec<_>>(),
    ) {
        AggregateStatus::Passed => OutcomeStatus::Passed,
        AggregateStatus::Failed => OutcomeStatus::Failed,
        AggregateStatus::Error => OutcomeStatus::Error,
        AggregateStatus::Incomplete => OutcomeStatus::Inconclusive,
    };
}
