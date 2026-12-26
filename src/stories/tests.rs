use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_qa_data_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "qa_forge_stories_{label}_{}_{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp qa_data dir");
    dir
}

#[test]
fn builtin_stories_require_live_evidence_and_prove_scoped_context_sizes() {
    let workspace = workspace_root_from_manifest();
    let qa_data = temp_qa_data_dir("builtin_scopes");

    let action = execute_story_with_reuse(
        builtin_story_markdown(StoryScope::Action),
        None,
        StoryRunMode::OfflineDeterministic,
        &workspace,
        &qa_data,
    )
    .expect("action story executes");
    let feature = execute_story_with_reuse(
        builtin_story_markdown(StoryScope::Feature),
        None,
        StoryRunMode::OfflineDeterministic,
        &workspace,
        &qa_data,
    )
    .expect("feature story executes");
    let project = execute_story_with_reuse(
        builtin_story_markdown(StoryScope::Project),
        None,
        StoryRunMode::OfflineDeterministic,
        &workspace,
        &qa_data,
    )
    .expect("project story executes");

    assert_eq!(action.status.aggregate_status, AggregateStatus::Incomplete);
    assert_eq!(feature.status.aggregate_status, AggregateStatus::Incomplete);
    assert_eq!(project.status.aggregate_status, AggregateStatus::Incomplete);

    assert_eq!(
        action.status.context_metrics.unit_label,
        CONTEXT_SIZE_UNIT_LABEL
    );
    assert!(action.status.context_metrics.bytes < feature.status.context_metrics.bytes);
    assert!(feature.status.context_metrics.bytes < project.status.context_metrics.bytes);
    assert!(action.status.context_metrics.chars < feature.status.context_metrics.chars);
    assert!(feature.status.context_metrics.chars < project.status.context_metrics.chars);

    let json_text = serde_json::to_string_pretty(&action.status).expect("serialize status json");
    assert!(json_text.contains("\"unit_label\": \"utf8_bytes_and_unicode_chars\""));
    assert!(!json_text.contains("measured_tokens"));
    assert!(action.markdown_evidence.contains("## Given"));
    assert!(
        action
            .markdown_evidence
            .contains("not measured model tokens")
    );

    let _ = fs::remove_dir_all(&qa_data);
}

#[test]
fn story_reuse_and_deterministic_replay_match_digest_and_outcome() {
    let workspace = workspace_root_from_manifest();
    let qa_data = temp_qa_data_dir("reuse_replay");
    let raw = builtin_story_markdown(StoryScope::Feature);

    let first = execute_story_with_reuse(
        raw,
        None,
        StoryRunMode::OfflineDeterministic,
        &workspace,
        &qa_data,
    )
    .expect("first run");
    assert!(!first.status.replay_deterministic);
    assert!(first.status.reused_from_digest.is_none());

    let second = execute_story_with_reuse(
        raw,
        Some(&first.status.story_digest_sha256),
        StoryRunMode::OfflineDeterministic,
        &workspace,
        &qa_data,
    )
    .expect("reused replay run");

    assert!(!second.status.replay_deterministic);
    assert_eq!(
        second.status.reused_from_digest.as_deref(),
        Some(first.status.story_digest_sha256.as_str())
    );
    assert_eq!(first.status.outcome, second.status.outcome);
    assert_eq!(first.status.context_metrics, second.status.context_metrics);

    let _ = fs::remove_dir_all(&qa_data);
}

#[test]
fn rejects_unapproved_unregistered_missing_gwt_and_unsafe_evidence_refs() {
    let missing_fm = "# No front matter\n## Given\n- a\n## When\n- b\n## Then\n- c\n";
    assert!(matches!(
        parse_story_markdown(missing_fm),
        Err(StoryError::MissingFrontMatter)
    ));

    let unapproved =
        builtin_story_markdown(StoryScope::Action).replace("approved: true", "approved: false");
    assert!(matches!(
        parse_story_markdown(&unapproved),
        Err(StoryError::UnapprovedStory)
    ));

    let unregistered_op = builtin_story_markdown(StoryScope::Action)
        .replace("- probe_fixture", "- run_arbitrary_shell");
    assert!(matches!(
        parse_story_markdown(&unregistered_op),
        Err(StoryError::UnregisteredOperation(_))
    ));

    let unsafe_ev = builtin_story_markdown(StoryScope::Action).replace(
        "evidence://qa-forge/web/action-search-submit",
        "../secrets/token.json",
    );
    assert!(matches!(
        parse_story_markdown(&unsafe_ev),
        Err(StoryError::InvalidEvidenceRef(_))
    ));

    let missing_then = r#"---
schema_version: 1
story_id: STORY-MISSING-THEN
version: 1
scope: action
fixture: web
approved: true
target_controls:
  - search-submit
operations:
  - probe_fixture
evidence_refs:
  - evidence://qa-forge/web/action-search-submit
---
# Missing Then
## Given
- Fixture ready
## When
- Click search-submit
"#;
    assert!(matches!(
        parse_story_markdown(missing_then),
        Err(StoryError::MissingGivenWhenThen(_))
    ));
}

#[test]
fn fails_closed_on_missing_source_control_missing_local_evidence_and_unrun_browser_op() {
    let workspace = workspace_root_from_manifest();
    let qa_data = temp_qa_data_dir("fail_closed");

    let missing_control = builtin_story_markdown(StoryScope::Action)
        .replace("- search-submit", "- nonexistent-control-id");
    let res_ctrl = execute_story_with_reuse(
        &missing_control,
        None,
        StoryRunMode::OfflineDeterministic,
        &workspace,
        &qa_data,
    )
    .expect("executes and fails closed");
    assert_eq!(res_ctrl.status.aggregate_status, AggregateStatus::Failed);

    let missing_local_ev = builtin_story_markdown(StoryScope::Action).replace(
        "evidence://qa-forge/web/action-search-submit",
        ".qa-data/missing_artifact.json",
    );
    let res_ev = execute_story_with_reuse(
        &missing_local_ev,
        None,
        StoryRunMode::OfflineDeterministic,
        &workspace,
        &qa_data,
    )
    .expect("executes and fails closed on missing local artifact");
    assert_eq!(res_ev.status.aggregate_status, AggregateStatus::Failed);

    let res_browser = execute_story_with_reuse(
        builtin_story_markdown(StoryScope::Action),
        None,
        StoryRunMode::OfflineDeterministic,
        &workspace,
        &qa_data,
    )
    .expect("executes and marks offline browser op incomplete");
    assert_eq!(
        res_browser.status.aggregate_status,
        AggregateStatus::Incomplete
    );

    let _ = fs::remove_dir_all(&qa_data);
}

#[test]
fn sanitizes_workspace_paths_and_control_characters_in_markdown_evidence() {
    let workspace = workspace_root_from_manifest();
    let raw = format!(
        "Report path: {}\x07\nDone",
        workspace.join("fixtures").join("web").display()
    );
    let sanitized = sanitize_story_text(&raw, &workspace);
    assert!(!sanitized.contains(&workspace.to_string_lossy().to_string()));
    assert!(sanitized.contains("<repo>"));
    assert!(!sanitized.contains('\x07'));
}
