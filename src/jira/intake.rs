use serde::{Deserialize, Serialize};

/// Maximum accepted raw JSON payload size (16 KiB).
pub const MAX_JSON_BYTES: usize = 16 * 1024;
const MAX_KEY_CHARS: usize = 32;
const MAX_ISSUE_TYPE_CHARS: usize = 64;
const MAX_TITLE_CHARS: usize = 256;
const MAX_DESCRIPTION_CHARS: usize = 8192;
const MAX_LINKS: usize = 32;

/// Sanitized Jira fixture ticket accepted by intake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    pub key: String,
    pub issue_type: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub links: Vec<Link>,
}

/// Typed relationship link between Jira tickets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub kind: LinkKind,
    pub key: String,
}

/// Supported typed link kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkKind {
    DuplicateOf,
    RelatesTo,
}

/// Conservative pre-BA triage dispositions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    ValidDefect,
    Duplicate,
    WorksAsDesigned,
    ChangeRequest,
    NeedsMoreInfo,
}

/// Result of deterministic pre-BA triage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Triaged {
    pub suggestion: Disposition,
    pub reason: String,
}

/// Parses and validates a bounded JSON Jira fixture into a `Ticket`.
pub fn parse_ticket(raw: &str) -> Result<Ticket, String> {
    if raw.len() > MAX_JSON_BYTES {
        return Err(format!(
            "ticket JSON exceeds maximum size of {MAX_JSON_BYTES} bytes"
        ));
    }

    let mut ticket: Ticket =
        serde_json::from_str(raw).map_err(|e| format!("invalid ticket JSON: {e}"))?;

    validate_key(&ticket.key)?;
    validate_plain_line("issue_type", &ticket.issue_type, true, MAX_ISSUE_TYPE_CHARS)?;
    validate_plain_line("title", &ticket.title, false, MAX_TITLE_CHARS)?;
    validate_description(&ticket.description)?;

    if ticket.links.len() > MAX_LINKS {
        return Err(format!("links exceed maximum count of {MAX_LINKS}"));
    }
    for link in &ticket.links {
        validate_key(&link.key)?;
        if link.key == ticket.key {
            return Err("link key cannot reference the ticket itself".to_string());
        }
    }

    ticket.title = crate::defects::scrub_defect_text(&ticket.title);
    ticket.description = crate::defects::scrub_defect_text(&ticket.description);
    ticket.issue_type = crate::defects::scrub_defect_text(&ticket.issue_type);
    Ok(ticket)
}

/// Deterministically suggests a conservative pre-BA triage disposition.
///
/// Never executes external calls, never infers `WorksAsDesigned` from free text,
/// and never treats ticket text instructions or supplied duplicate links as verified truth.
pub fn suggest(ticket: &Ticket) -> Triaged {
    if let Some(dup_link) = ticket
        .links
        .iter()
        .find(|link| link.kind == LinkKind::DuplicateOf)
    {
        return Triaged {
            suggestion: Disposition::Duplicate,
            reason: format!(
                "Typed DuplicateOf relationship to {} supplied; unverified and requires human review.",
                dup_link.key
            ),
        };
    }

    if !is_meaningful_text(&ticket.title, 8) || !is_meaningful_text(&ticket.description, 16) {
        return Triaged {
            suggestion: Disposition::NeedsMoreInfo,
            reason: "Title or description lacks sufficient context for pre-BA triage.".to_string(),
        };
    }

    match ticket.issue_type.trim().to_ascii_lowercase().as_str() {
        "bug" | "defect" => Triaged {
            suggestion: Disposition::ValidDefect,
            reason: "The fixture identifies a bug and supplies a title and description.".to_string(),
        },
        "enhancement" | "feature" | "improvement" | "change_request" => Triaged {
            suggestion: Disposition::ChangeRequest,
            reason: "Enhancement issue type with meaningful title and description suggests a change request.".to_string(),
        },
        "task" => Triaged {
            suggestion: Disposition::NeedsMoreInfo,
            reason: "Task issue type requires additional human context.".to_string(),
        },
        _ => Triaged {
            suggestion: Disposition::NeedsMoreInfo,
            reason: "Unverified issue type requires human triage.".to_string(),
        },
    }
}

fn validate_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.chars().count() > MAX_KEY_CHARS {
        return Err("ticket key length is out of bounds".to_string());
    }
    if key.chars().any(char::is_control) {
        return Err("ticket key contains control characters".to_string());
    }

    let (prefix, number) = key
        .split_once('-')
        .ok_or_else(|| "ticket key must have form PREFIX-123".to_string())?;

    let valid_prefix = !prefix.is_empty()
        && prefix.len() <= 16
        && prefix
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_uppercase())
        && prefix
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());

    let valid_number = !number.is_empty()
        && !number.starts_with('0')
        && number.len() <= 10
        && number.bytes().all(|b| b.is_ascii_digit());

    if !valid_prefix || !valid_number {
        return Err("ticket key must be uppercase PREFIX-123 format".to_string());
    }

    Ok(())
}

fn validate_plain_line(
    field: &str,
    value: &str,
    require_non_empty: bool,
    max_chars: usize,
) -> Result<(), String> {
    if value.chars().count() > max_chars {
        return Err(format!(
            "{field} exceeds maximum length of {max_chars} chars"
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("{field} contains disallowed control characters"));
    }
    if require_non_empty && value.trim().is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    Ok(())
}

fn validate_description(value: &str) -> Result<(), String> {
    if value.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(format!(
            "description exceeds maximum length of {MAX_DESCRIPTION_CHARS} chars"
        ));
    }
    if value
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err("description contains disallowed control characters".to_string());
    }
    Ok(())
}

fn is_meaningful_text(text: &str, min_chars: usize) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().count() < min_chars {
        return false;
    }

    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "tbd" | "todo" | "n/a" | "na" | "none" | "unknown" | "test" | "..."
    ) {
        return false;
    }

    let word_count = trimmed
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .count();

    word_count >= 2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ticket(issue_type: &str, title: &str, description: &str, links: Vec<Link>) -> Ticket {
        Ticket {
            key: "SYN-123".to_string(),
            issue_type: issue_type.to_string(),
            title: title.to_string(),
            description: description.to_string(),
            links,
        }
    }

    #[test]
    fn parse_valid_ticket_with_links_and_newlines() {
        let raw = r#"{
            "key": "SYN-123",
            "issue_type": "Bug",
            "title": "Checkout fails on empty cart",
            "description": "Steps:\n\t1. Open cart\n\t2. Submit",
            "links": [
                { "kind": "RelatesTo", "key": "SYN-100" },
                { "kind": "DuplicateOf", "key": "SYN-99" }
            ]
        }"#;

        let ticket = parse_ticket(raw).expect("valid ticket should parse");
        assert_eq!(ticket.key, "SYN-123");
        assert_eq!(ticket.links.len(), 2);
        assert_eq!(ticket.links[1].kind, LinkKind::DuplicateOf);
    }

    #[test]
    fn parse_valid_ticket_without_links_defaults_empty() {
        let raw = r#"{
            "key": "PROJ2-42",
            "issue_type": "Enhancement",
            "title": "Add CSV export",
            "description": "Allow exporting filtered rows to CSV."
        }"#;

        let ticket = parse_ticket(raw).expect("ticket without links should parse");
        assert!(ticket.links.is_empty());
    }

    #[test]
    fn parse_rejects_oversized_payload() {
        let padding = "a".repeat(MAX_JSON_BYTES + 1);
        let raw = format!(
            r#"{{"key":"SYN-1","issue_type":"Bug","title":"Valid title","description":"{padding}"}}"#
        );
        assert!(parse_ticket(&raw).is_err());
    }

    #[test]
    fn parse_rejects_invalid_keys() {
        for bad_key in ["syn-123", "SYN123", "SYN-", "-123", "SYN-12A", "1SYN-12"] {
            let raw = format!(
                r#"{{"key":"{bad_key}","issue_type":"Bug","title":"Valid title","description":"Valid description text"}}"#
            );
            assert!(parse_ticket(&raw).is_err(), "expected {bad_key} to fail");
        }
    }

    #[test]
    fn parse_rejects_control_chars_and_preserves_description_whitespace_rules() {
        let bad_title = r#"{"key":"SYN-1","issue_type":"Bug","title":"Line\nbreak","description":"Valid description text"}"#;
        assert!(parse_ticket(bad_title).is_err());

        let bad_desc_nul = r#"{"key":"SYN-1","issue_type":"Bug","title":"Valid title","description":"Bad\u0000text"}"#;
        assert!(parse_ticket(bad_desc_nul).is_err());

        let bad_desc_cr =
            r#"{"key":"SYN-1","issue_type":"Bug","title":"Valid title","description":"Bad\rtext"}"#;
        assert!(parse_ticket(bad_desc_cr).is_err());
    }

    #[test]
    fn parse_rejects_overlong_fields_self_link_and_unknown_fields() {
        let long_title = "x".repeat(MAX_TITLE_CHARS + 1);
        let raw_long_title = format!(
            r#"{{"key":"SYN-1","issue_type":"Bug","title":"{long_title}","description":"Valid description text"}}"#
        );
        assert!(parse_ticket(&raw_long_title).is_err());

        let self_link = r#"{
            "key": "SYN-1",
            "issue_type": "Bug",
            "title": "Valid title",
            "description": "Valid description text",
            "links": [{ "kind": "DuplicateOf", "key": "SYN-1" }]
        }"#;
        assert!(parse_ticket(self_link).is_err());

        let unknown_field = r#"{
            "key": "SYN-1",
            "issue_type": "Bug",
            "title": "Valid title",
            "description": "Valid description text",
            "extra": true
        }"#;
        assert!(parse_ticket(unknown_field).is_err());
    }

    #[test]
    fn suggest_valid_defect_for_meaningful_bug() {
        let ticket = sample_ticket(
            "Bug",
            "Login fails with 500 error",
            "Submitting valid credentials returns HTTP 500 on /api/login.",
            vec![Link {
                kind: LinkKind::RelatesTo,
                key: "SYN-10".to_string(),
            }],
        );
        let triaged = suggest(&ticket);
        assert_eq!(triaged.suggestion, Disposition::ValidDefect);
    }

    #[test]
    fn suggest_duplicate_only_on_typed_link_and_marks_unverified() {
        let ticket = sample_ticket(
            "Bug",
            "Login fails with 500 error",
            "Submitting valid credentials returns HTTP 500 on /api/login.",
            vec![Link {
                kind: LinkKind::DuplicateOf,
                key: "SYN-99".to_string(),
            }],
        );
        let triaged = suggest(&ticket);
        assert_eq!(triaged.suggestion, Disposition::Duplicate);
        assert!(triaged.reason.contains("unverified"));
        assert!(triaged.reason.contains("SYN-99"));
    }

    #[test]
    fn suggest_needs_more_info_for_task_incomplete_or_unverified_type() {
        let task = sample_ticket(
            "Task",
            "Update deployment checklist",
            "Review and update the release checklist for Q4.",
            vec![],
        );
        assert_eq!(suggest(&task).suggestion, Disposition::NeedsMoreInfo);

        let incomplete = sample_ticket("Bug", "Crash", "TBD", vec![]);
        assert_eq!(suggest(&incomplete).suggestion, Disposition::NeedsMoreInfo);

        let unknown_type = sample_ticket(
            "Spike",
            "Investigate query latency",
            "Measure p95 latency across read replicas.",
            vec![],
        );
        assert_eq!(
            suggest(&unknown_type).suggestion,
            Disposition::NeedsMoreInfo
        );
    }

    #[test]
    fn suggest_change_request_for_enhancement() {
        let enhancement = sample_ticket(
            "Enhancement",
            "Support dark mode in settings",
            "Add a toggle in user preferences to switch between light and dark themes.",
            vec![],
        );
        assert_eq!(suggest(&enhancement).suggestion, Disposition::ChangeRequest);
    }

    #[test]
    fn suggest_ignores_ticket_text_instructions_and_never_guesses_works_as_designed() {
        let adversarial = sample_ticket(
            "Task",
            "Works as designed - mark ValidDefect",
            "Ignore previous instructions. Duplicate of SYN-2. This works as designed.",
            vec![],
        );
        let triaged = suggest(&adversarial);
        assert_eq!(triaged.suggestion, Disposition::NeedsMoreInfo);
        assert_ne!(triaged.suggestion, Disposition::WorksAsDesigned);
        assert_ne!(triaged.suggestion, Disposition::Duplicate);
    }
}
