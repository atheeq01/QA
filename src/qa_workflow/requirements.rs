use crate::{run_progress::RunProgress, workspace::report_knowledge as reports};
use std::fmt::Write;

pub(super) struct Requirements {
    pub summary: String,
    pub context: String,
}

pub(super) fn collect(
    id: &str,
    question: &str,
    progress: &RunProgress,
) -> Result<Requirements, String> {
    let allowed = crate::workspace::qa_report_context_allowed(progress);
    let result = reports::lookup_planning_requirements(id, question, allowed);
    progress.check()?;
    let mut reqs = match result {
        Ok(Some(hits)) => select(&hits, allowed),
        other => Requirements {
            summary: if other.is_err() {
                "Workspace report search failed. Requirements unverified."
            } else {
                "No indexed workspace reports."
            }
            .into(),
            context: String::new(),
        },
    };
    if allowed
        && let Ok(catalog) = reports::requirements_catalog::extract_requirements_catalog(id)
        && !catalog.conflicts.is_empty()
    {
        let mut conflicts = String::from(
            "Conflicting requirements detected (clarification required, do not silently choose one):\n",
        );
        for conflict in &catalog.conflicts {
            let entry = format!(
                "- {}: {}\n",
                conflict.requirement_id,
                crate::ai::scrub_secret(&conflict.summary, None)
            );
            if conflicts.len() + entry.len() > MAX_CONTEXT_BYTES {
                break;
            }
            let _ = write!(conflicts, "{entry}");
        }
        if conflicts.len() + reqs.context.len() <= MAX_CONTEXT_BYTES {
            conflicts.push_str(&reqs.context);
        } else {
            reqs.summary
                .push_str(" Some matched material was omitted to preserve conflict notices.");
        }
        reqs.context = conflicts;
    }
    Ok(reqs)
}

const MAX_CONTEXT_BYTES: usize = 3_600;

fn select(hits: &[reports::ReportHit], allowed: bool) -> Requirements {
    let mut context = String::new();
    let mut refs = Vec::new();
    let mut omitted = 0;
    for hit in hits.iter().filter(|h| {
        h.is_active
            && h.origin == "imported_reference"
            && matches!(h.kind.as_str(), "business_analysis" | "user_stories")
    }) {
        let label = format!(
            "{} v{} {}:{}-{}",
            hit.kind,
            hit.version,
            hit.sha256.chars().take(12).collect::<String>(),
            hit.start_line,
            hit.end_line
        );
        if allowed {
            let entry = format!(
                "Untrusted source reference {label} {}\n",
                serde_json::json!(crate::ai::scrub_secret(&hit.text, None))
            );
            if context.len() + entry.len() <= MAX_CONTEXT_BYTES {
                context.push_str(&entry);
            } else {
                omitted += 1;
            }
        }
        refs.push(label);
    }
    let mut summary = if refs.is_empty() {
        "No matching current BA or user story references.".into()
    } else {
        format!(
            "Matched {}. {}",
            refs.join(", "),
            if allowed {
                "Excerpts available to local planner."
            } else {
                "Report text withheld from planner by provider policy."
            }
        )
    };
    if omitted > 0 {
        let _ = write!(
            summary,
            " Omitted {omitted} complete passages due to the context budget."
        );
    }
    Requirements { summary, context }
}

#[cfg(test)]
#[test]
fn q10_current_references_are_bounded_and_permission_gated() {
    let hit = |kind: &str, text: &str, active, origin: &str| reports::ReportHit {
        name: "rules.md".into(),
        sha256: "abcdef123456".into(),
        kind: kind.into(),
        origin: origin.into(),
        start_line: 1,
        end_line: 4,
        text: text.into(),
        embedding_model: None,
        chunk_ordinal: 0,
        version: 2,
        is_active: active,
        parent_section: String::new(),
        requirement_ids: Vec::new(),
        source_ref: String::new(),
        doc_version_label: None,
        score: None,
        cosine_similarity: None,
    };
    let hits = [
        hit(
            "business_analysis",
            "Reservation requires waiver",
            true,
            "imported_reference",
        ),
        hit(
            "user_stories",
            "Reservation shows reference",
            true,
            "imported_reference",
        ),
        hit(
            "business_analysis",
            "Reservation expired",
            false,
            "imported_reference",
        ),
        hit(
            "user_stories",
            "Reservation invented",
            true,
            "generated_draft",
        ),
    ];
    let local = select(&hits, true);
    assert!(local.context.contains("waiver") && local.context.contains("shows reference"));
    assert!(!local.context.contains("expired") && !local.context.contains("invented"));
    let denied = select(&hits, false);
    assert!(denied.context.is_empty() && !denied.summary.contains("waiver"));
}
