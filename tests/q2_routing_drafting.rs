use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};
use ui_automation::{
    agent::ChatIntent,
    qa_catalog::conversations,
    run_progress::RunProgress,
    runtime,
    workspace::{
        self,
        report_knowledge::{ReportKind, import_report},
    },
};

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "q2-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        runtime::set_host_data_root(&root.join("data")).unwrap();
        root
    })
}

fn register(name: &str) -> String {
    let dir = root().join(name);
    fs::create_dir_all(&dir).unwrap();
    serde_json::to_value(workspace::register(&dir).unwrap()).unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}

#[test]
fn ordinary_report_chat_respects_local_mode_and_reports_semantic_fallback() {
    use ui_automation::workspace::report_knowledge::retrieval::SearchStrategy;
    let id = register("report-mode");
    import_report(
        &id,
        "returns.md",
        ReportKind::BusinessAnalysis,
        "Asterplum purchases can be returned within 30 days.",
        false,
    )
    .unwrap();
    for (chat, authorized) in [
        ("72345678-1234-4123-8123-123456789012", false),
        ("82345678-1234-4123-8123-123456789012", true),
    ] {
        let turn = conversations::begin(
            Some(&id),
            chat,
            "How long do I have to return an Asterplum purchase?",
        )
        .unwrap();
        let progress = RunProgress::default();
        progress
            .bind_provider_conversation(turn.provider_scope)
            .unwrap();
        let reply = conversations::answer_report_turn_with_strategy(
            &id,
            chat,
            turn.sequence,
            authorized,
            SearchStrategy::Semantic,
            &progress,
        )
        .unwrap();
        assert_eq!(reply.reports.len(), 1);
        assert!(reply.reports[0].text.contains("30 days"));
        assert_eq!(
            reply.answer.contains("vector search was unavailable"),
            authorized
        );
        let coverage = workspace::report_knowledge::get_coverage(&id).unwrap();
        assert_eq!(coverage.api_requests, 0);
    }
}

#[test]
fn a1_a2_test_drafting_and_plans_never_route_to_execution() {
    let id = register("a1-a2");
    let chat = "11111111-1111-4111-8111-111111111111";

    for prompt in [
        "Create test cases for login",
        "Create a test plan for the order form",
        "Write test cases for login",
        "Draft tests for login",
        "Generate 10 test cases for this project",
    ] {
        let prep = conversations::begin(Some(&id), chat, prompt).unwrap();
        assert_eq!(
            prep.route,
            ChatIntent::ReportDraft,
            "A1 '{prompt}' must route to ReportDraft, got {:?}",
            prep.route
        );
        assert!(!prep.execute, "A1 '{prompt}' must have execute=false");
        assert!(
            conversations::claim_workflow_turn(&id, chat, prep.sequence).is_err(),
            "A1 '{prompt}' must reject workflow claim"
        );
        assert_eq!(
            conversations::claim_case_draft_turn(&id, chat, prep.sequence).unwrap(),
            prompt
        );
        assert!(conversations::claim_case_draft_turn(&id, chat, prep.sequence).is_err());
    }

    // A2: repeat after a prior execution run + explicit "Do not run anything"
    let run_turn = conversations::begin(Some(&id), chat, "Run the approved login test").unwrap();
    assert_eq!(run_turn.route, ChatIntent::Execution);
    assert!(run_turn.execute);
    assert!(conversations::claim_case_draft_turn(&id, chat, run_turn.sequence).is_err());
    conversations::finish(
        Some(&id),
        chat,
        run_turn.sequence,
        json!({"workflow": {"run_id": "prev-1", "steps": []}}),
        None,
    )
    .unwrap();

    for prompt in [
        "Create test cases for login",
        "Write test cases for login",
        "Do not run anything, explain login",
    ] {
        let prep = conversations::begin(Some(&id), chat, prompt).unwrap();
        assert!(!prep.execute, "A2 '{prompt}' must remain read-only");
        assert!(
            conversations::claim_workflow_turn(&id, chat, prep.sequence).is_err(),
            "A2 '{prompt}' must reject workflow claim"
        );
    }
}

#[test]
fn a3_approved_execution_vs_ambiguous_clarification() {
    let id = register("a3-ambiguity");
    let chat = "44444444-4444-4444-8444-444444444444";

    let approved = conversations::begin(Some(&id), chat, "Run the approved login test").unwrap();
    assert_eq!(approved.route, ChatIntent::Execution);
    assert!(approved.execute);

    // Ambiguous request with no target or prior run must not execute.
    let ambiguous = conversations::begin(Some(&id), chat, "check that").unwrap();
    assert!(!ambiguous.execute);
    assert_ne!(ambiguous.route, ChatIntent::Execution);
}

#[test]
fn a4_paraphrased_business_policies_vs_source_code() {
    let id = register("a4-paraphrase");
    let chat = "22222222-2222-4222-8222-222222222222";
    import_report(
        &id,
        "warranty.md",
        ReportKind::BusinessAnalysis,
        "# Warranty & Returns\nAsterplum warranty period is 30 days. Customers can send a purchase back within 7 days. VIOLET731.",
        false,
    )
    .unwrap();

    for prompt in [
        "What is the warranty period?",
        "How long do I have to send a purchase back?",
    ] {
        let prep = conversations::begin(Some(&id), chat, prompt).unwrap();
        assert_eq!(
            prep.route,
            ChatIntent::Report,
            "A4 '{prompt}' must route to Report, got {:?}",
            prep.route
        );
        let p = RunProgress::default();
        p.bind_provider_conversation(prep.provider_scope).unwrap();
        let reply = conversations::answer_report_turn(&id, chat, prep.sequence, false, &p).unwrap();
        assert!(
            !reply.reports.is_empty(),
            "A4 '{prompt}' should cite policy"
        );
    }

    let src = conversations::begin(
        Some(&id),
        chat,
        "How does the refund function work in source?",
    )
    .unwrap();
    assert_eq!(
        src.route,
        ChatIntent::SourceAnalysis,
        "A4 source question must route to SourceAnalysis, got {:?}",
        src.route
    );
}

#[test]
fn a5_a6_conflicting_deadlines_followup_and_offline_editable_draft() {
    let id = register("a5-a6");
    let chat = "33333333-3333-4333-8333-333333333333";

    import_report(
        &id,
        "refund.md",
        ReportKind::BusinessAnalysis,
        "# Asterplum returns\nAsterplum purchases qualify for a refund through day 7. Reference VIOLET731.",
        false,
    )
    .unwrap();
    // Unrelated amount in warehouse.md should NOT trigger a conflict when asking about refund
    import_report(
        &id,
        "warehouse.md",
        ReportKind::Other,
        "# Warehouse\nWarehouse stock count is 150.",
        false,
    )
    .unwrap();

    let t1 = conversations::begin(
        Some(&id),
        chat,
        "How long do I have to return an Asterplum purchase?",
    )
    .unwrap();
    let p1 = RunProgress::default();
    p1.bind_provider_conversation(t1.provider_scope).unwrap();
    let r1 = conversations::answer_report_turn(&id, chat, t1.sequence, false, &p1).unwrap();
    assert!(!r1.answer.contains("Conflicting current policies detected"));
    conversations::finish(
        Some(&id),
        chat,
        t1.sequence,
        json!({"text": r1.answer, "reports": r1.reports}),
        None,
    )
    .unwrap();

    // A6: offline editable draft template when model access is disabled
    let t_draft = conversations::begin(Some(&id), chat, "Draft tests for that rule").unwrap();
    let p_draft = RunProgress::default();
    p_draft
        .bind_provider_conversation(t_draft.provider_scope)
        .unwrap();
    let r_draft =
        conversations::answer_report_turn(&id, chat, t_draft.sequence, true, &p_draft).unwrap();
    assert_eq!(p_draft.snapshot().model_requests, 0);
    assert!(
        r_draft.answer.contains("[R1]")
            && r_draft
                .answer
                .to_ascii_lowercase()
                .contains("open expectation"),
        "A6 offline draft must include citation and editable open-expectation template: {}",
        r_draft.answer
    );

    // Now import a conflicting current policy (day 14) and ask for a follow-up draft -> must detect conflict!
    import_report(
        &id,
        "warranty-policy.md",
        ReportKind::BusinessAnalysis,
        "# Asterplum warranty\nAsterplum purchases qualify for a refund through day 14. Reference TEAL714.",
        false,
    )
    .unwrap();
    let t_follow = conversations::begin(Some(&id), chat, "Draft tests for that rule").unwrap();
    let p_follow = RunProgress::default();
    p_follow
        .bind_provider_conversation(t_follow.provider_scope)
        .unwrap();
    let r_follow =
        conversations::answer_report_turn(&id, chat, t_follow.sequence, true, &p_follow).unwrap();
    assert!(
        r_follow
            .answer
            .contains("Conflicting current policies detected")
            && r_follow.answer.contains("[R1]")
            && r_follow.answer.contains("[R2]"),
        "A5 follow-up draft must detect conflicting deadline and preserve both citations: {}",
        r_follow.answer
    );
}
