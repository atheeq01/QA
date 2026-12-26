use super::chunker::extract_requirement_ids;
use super::requirements_catalog::{DocumentedTestCase, derive_module};
use std::collections::BTreeSet;

struct PendingCase {
    id: String,
    scenario: String,
    story_id: String,
    module: String,
    story_reqs: BTreeSet<String>,
    body: Vec<String>,
}

pub(super) fn cases(
    doc: &str,
    section: &str,
    source: &str,
    status: &str,
    text: &str,
) -> Vec<DocumentedTestCase> {
    let mut out = Vec::new();
    let mut current_story: Option<(String, String, BTreeSet<String>)> = None;
    let mut pending: Option<PendingCase> = None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || is_table_row(line) || is_page_marker(line) {
            continue;
        }

        if let Some(story_id) = parse_story_heading(line) {
            flush_pending(&mut pending, doc, source, status, &mut out);
            let module = derive_module(&story_id, section);
            let mut reqs = BTreeSet::new();
            reqs.insert(story_id.clone());
            current_story = Some((story_id, module, reqs));
            continue;
        }

        if let Some((ac_id, scenario)) = parse_ac_heading(line) {
            flush_pending(&mut pending, doc, source, status, &mut out);
            if let Some((story_id, module, story_reqs)) = &current_story {
                pending = Some(PendingCase {
                    id: ac_id,
                    scenario,
                    story_id: story_id.clone(),
                    module: module.clone(),
                    story_reqs: story_reqs.clone(),
                    body: Vec::new(),
                });
            }
            continue;
        }

        if line.starts_with('#') {
            flush_pending(&mut pending, doc, source, status, &mut out);
            current_story = None;
        } else if let Some(case) = pending.as_mut() {
            case.body.push(clean_body_line(line));
        } else if let Some((_, _, story_reqs)) = current_story.as_mut() {
            for id in extract_requirement_ids(line) {
                let upper = id.to_ascii_uppercase();
                if !upper.starts_with("AC-") {
                    story_reqs.insert(upper);
                }
            }
        }
    }

    flush_pending(&mut pending, doc, source, status, &mut out);
    out
}

fn flush_pending(
    pending: &mut Option<PendingCase>,
    doc: &str,
    source: &str,
    status: &str,
    out: &mut Vec<DocumentedTestCase>,
) {
    let Some(case) = pending.take() else {
        return;
    };
    // PDF line breaks often split the action in the middle of a sentence.
    let text = case.body.join(" ");
    let mut body = text
        .split_inclusive(". ")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(action) = body.next() else {
        return;
    };
    let rest: Vec<&str> = body.collect();
    let expected_result = rest.join(" ");

    let mut req_ids = case.story_reqs;
    req_ids.insert(case.story_id);
    for text in std::iter::once(action).chain(rest.iter().copied()) {
        for id in extract_requirement_ids(text) {
            let upper = id.to_ascii_uppercase();
            if !upper.starts_with("AC-") {
                req_ids.insert(upper);
            }
        }
    }

    let title = format!("{}: {}", case.scenario, action);
    out.push(DocumentedTestCase {
        id: case.id,
        title,
        module: case.module,
        requirement_ids: req_ids.into_iter().collect(),
        source_document: doc.to_owned(),
        source_ref: source.to_owned(),
        expected_result,
        approval_status: status.to_owned(),
    });
}

fn parse_story_heading(line: &str) -> Option<String> {
    let had_hash = line.starts_with('#');
    let rest = line.trim_start_matches('#').trim_start();
    let end = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .unwrap_or(rest.len());
    let token = &rest[..end];
    if !is_story_id(token) {
        return None;
    }
    let after = rest[end..].trim_start();
    if !had_hash && !starts_with_delimiter(after) {
        return None;
    }
    Some(token.to_ascii_uppercase())
}

fn is_story_id(token: &str) -> bool {
    let upper = token.to_ascii_uppercase();
    let Some(rest) = upper
        .strip_prefix("US-")
        .or_else(|| upper.strip_prefix("STORY-"))
        .or_else(|| upper.strip_prefix("EPIC-"))
    else {
        return false;
    };
    !rest.is_empty() && rest.chars().any(|c| c.is_ascii_digit())
}

fn parse_ac_heading(line: &str) -> Option<(String, String)> {
    let rest = line.trim_start_matches('#').trim_start();
    let end = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '.')
        .unwrap_or(rest.len());
    let id = &rest[..end];
    let after_prefix = id
        .strip_prefix("AC-")
        .or_else(|| id.strip_prefix("ac-"))
        .or_else(|| id.strip_prefix("Ac-"))?;
    if !after_prefix
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit())
    {
        return None;
    }

    let after_id = rest[end..].trim_start();
    let after_delim = strip_delimiter(after_id)?.trim();
    if after_delim.is_empty() {
        return None;
    }
    Some((id.to_ascii_uppercase(), after_delim.to_owned()))
}

fn starts_with_delimiter(s: &str) -> bool {
    strip_delimiter(s).is_some()
}

fn strip_delimiter(s: &str) -> Option<&str> {
    let first = s.chars().next()?;
    if matches!(first, '·' | '•' | '—' | '–' | '-' | ':' | '|') {
        Some(&s[first.len_utf8()..])
    } else {
        None
    }
}

fn clean_body_line(line: &str) -> String {
    line.strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("• "))
        .unwrap_or(line)
        .trim()
        .to_owned()
}

fn is_table_row(line: &str) -> bool {
    line.starts_with('|') || line.matches('|').count() >= 2
}

fn is_page_marker(line: &str) -> bool {
    if line.starts_with("<!-- Page ") || line.starts_with("[Page ") {
        return true;
    }
    let trimmed = line.trim_matches(|c: char| c == '-' || c == '=' || c.is_whitespace());
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("page ") {
        let first = rest.split_whitespace().next().unwrap_or("");
        return !first.is_empty() && first.chars().all(|c| c.is_ascii_digit());
    }
    if let Some((left, right)) = trimmed.split_once('/') {
        let l = left.trim();
        let r = right.trim();
        return !l.is_empty()
            && !r.is_empty()
            && l.chars().all(|c| c.is_ascii_digit())
            && r.chars().all(|c| c.is_ascii_digit());
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_narrative_cases_and_links_story_and_rules() {
        let text = "\
## US-FOO-01 — Record foo
As a user I want to record foo.
Rule BR-FOO-01
Page 1 of 4
AC-01A · Normal
Perform foo.
Foo appears.
AC-01B · Boundary
Submit empty foo.
Validation error BR-FOO-02 is shown.
";
        let got = cases("Spec.pdf", "Foo", "Spec.pdf §2", "Approved", text);
        assert_eq!(got.len(), 2);

        assert_eq!(got[0].id, "AC-01A");
        assert_eq!(got[0].title, "Normal: Perform foo.");
        assert_eq!(got[0].expected_result, "Foo appears.");
        assert_eq!(got[0].module, "FOO");
        assert_eq!(got[0].source_document, "Spec.pdf");
        assert_eq!(got[0].source_ref, "Spec.pdf §2");
        assert_eq!(got[0].approval_status, "Approved");
        assert_eq!(got[0].requirement_ids, vec!["BR-FOO-01", "US-FOO-01"]);

        assert_eq!(got[1].id, "AC-01B");
        assert_eq!(got[1].title, "Boundary: Submit empty foo.");
        assert_eq!(
            got[1].expected_result,
            "Validation error BR-FOO-02 is shown."
        );
        assert_eq!(
            got[1].requirement_ids,
            vec!["BR-FOO-01", "BR-FOO-02", "US-FOO-01"]
        );
    }

    #[test]
    fn ignores_casual_refs_tables_page_markers_and_empty_bodies() {
        let text = "\
AC-00A · Orphan
Should not be emitted without a story.
## US-ORD-02 — Order cancellation
Rule BR-ORD-09
See AC-01A for details.
AC-01A is mentioned casually without delimiter.
| AC-02A | Table | Row |
AC-03A · Empty
--- Page 2 ---
AC-04A · Valid
Cancel order.
Order status becomes cancelled.
";
        let got = cases("Spec.pdf", "Orders", "Spec.pdf §3", "Draft", text);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, "AC-04A");
        assert_eq!(got[0].module, "Orders");
        assert_eq!(got[0].title, "Valid: Cancel order.");
        assert_eq!(got[0].expected_result, "Order status becomes cancelled.");
        assert_eq!(got[0].requirement_ids, vec!["BR-ORD-09", "US-ORD-02"]);
    }
}
