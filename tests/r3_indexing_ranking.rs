use rusqlite::{Connection, params};
use std::{
    fs,
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use ui_automation::{
    qa_catalog::conversations,
    run_progress::RunProgress,
    runtime,
    workspace::{
        self,
        report_knowledge::{
            ReportKind, get_coverage, import_report, import_report_with_embedder,
            search_with_progress, search_with_status,
        },
    },
};

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "r3-{}-{}",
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

fn encode_vec(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn seed_query_vector(id: &str, query: &str, vec768: &[f32]) {
    use sha2::{Digest, Sha256};
    let db_path = root().join(format!("data/report-knowledge/{id}.sqlite3"));
    let db = Connection::open(&db_path).unwrap();
    let q_digest = format!("{:x}", Sha256::digest(query.as_bytes()));
    db.execute(
        "INSERT OR REPLACE INTO query_vector(model, query_sha256, vector, dimensions) VALUES (?1, ?2, ?3, 768)",
        params!["gemini-embedding-001", q_digest, encode_vec(vec768)],
    )
    .unwrap();
}

#[test]
fn c01_drafts_only_shows_zero_vectors_and_keyword_fallback() {
    let id = register("c01-drafts");
    let empty_cov = get_coverage(&id).unwrap();
    assert_eq!(empty_cov.readiness, "No reports");
    assert_eq!(empty_cov.actual_query_mode, "none");

    import_report(
        &id,
        "BA.md",
        ReportKind::BusinessAnalysis,
        "# Draft BA\nAsterplum return window draft is 7 days.",
        false,
    )
    .unwrap();

    let cov = get_coverage(&id).unwrap();
    assert_eq!(cov.readiness, "Keyword only");
    assert_eq!(cov.actual_query_mode, "keyword_only");
    assert_eq!(cov.valid_vectors, 0);
    assert!(cov.total_chunks >= 1);

    let progress = RunProgress::default();
    let res = search_with_status(&id, "Asterplum", true, false, &progress).unwrap();
    assert_eq!(progress.snapshot().model_requests, 0);
    assert_eq!(res.mode_used, "keyword_only");
    assert!(res.fallback_reason.is_some());
    assert_eq!(res.hits.len(), 1);
    assert!(res.hits[0].text.contains("7 days"));
}

#[test]
fn c02_mixed_local_and_embedded_reports_remain_findable() {
    let id = register("c02-mixed");
    let mut vec768 = vec![0.0_f32; 768];
    vec768[0] = 1.0;

    let embedded = import_report_with_embedder(
        &id,
        "synthetic-refund.md",
        ReportKind::BusinessAnalysis,
        "# Synthetic\nAsterplum purchases qualify for a refund through day 7. VIOLET731.",
        true,
        |texts| Ok(vec![vec768.clone(); texts.len()]),
    )
    .unwrap();

    let local_only = import_report(
        &id,
        "local-shipping.md",
        ReportKind::Other,
        "# Local Shipping\nAsterplum express shipping takes 2 days. LOCALONLY2.",
        false,
    )
    .unwrap();

    let cov = get_coverage(&id).unwrap();
    assert_eq!(cov.readiness, "Partially embedded");
    assert_eq!(cov.actual_query_mode, "mixed_keyword_and_vector");
    assert_eq!(cov.active_documents, 2);
    assert_eq!(cov.valid_vectors, 1);
    assert_eq!(cov.total_chunks, 2);
    assert!(cov.fallback_reason.is_some());

    seed_query_vector(&id, "Asterplum", &vec768);
    let progress = RunProgress::default();
    let res = search_with_status(&id, "Asterplum", true, false, &progress).unwrap();
    assert_eq!(progress.snapshot().model_requests, 0);
    assert_eq!(res.mode_used, "mixed_keyword_and_vector");
    assert!(res.hits.iter().any(|h| h.sha256 == embedded.sha256));
    assert!(res.hits.iter().any(|h| h.sha256 == local_only.sha256));
}

#[test]
fn c03_word_boundaries_singular_plural_and_unknown_policy() {
    let id = register("c03-lexical");
    import_report(
        &id,
        "refund.md",
        ReportKind::BusinessAnalysis,
        "# Asterplum returns\nAsterplum purchases qualify for a refund through day 7. Reference VIOLET731.",
        false,
    )
    .unwrap();
    import_report(
        &id,
        "warehouse.md",
        ReportKind::Other,
        "# Warehouse\nWarehouse stock count is 150.",
        false,
    )
    .unwrap();

    let progress = RunProgress::default();
    let singular = search_with_progress(&id, "refund", false, &progress).unwrap();
    assert_eq!(
        singular.len(),
        1,
        "singular 'refund' should match refund.md"
    );
    assert!(singular[0].text.contains("VIOLET731"));

    let plural = search_with_progress(&id, "refunds", false, &progress).unwrap();
    assert_eq!(plural.len(), 1, "plural 'refunds' should match 'refund'");
    assert!(plural[0].text.contains("VIOLET731"));

    let war = search_with_progress(&id, "war", false, &progress).unwrap();
    assert!(
        war.is_empty(),
        "word 'war' must not match 'Warehouse', got {} hits",
        war.len()
    );

    let unknown = search_with_progress(&id, "nonexistentpolicy999", false, &progress).unwrap();
    assert!(unknown.is_empty());
}

#[test]
fn c04_abstains_on_near_zero_cosine_similarity() {
    let id = register("c04-abstain");
    let relevant = import_report(
        &id,
        "refund.md",
        ReportKind::BusinessAnalysis,
        "Asterplum purchases qualify for a refund through day 7. Reference VIOLET731.",
        false,
    )
    .unwrap();
    let unrelated = import_report(
        &id,
        "cafeteria.md",
        ReportKind::Other,
        "Tuesday lunch menu includes tomato soup.",
        false,
    )
    .unwrap();

    let mut q_vec = vec![0.0_f32; 768];
    q_vec[0] = 1.0;
    seed_query_vector(&id, "unrelated query", &q_vec);

    let db_path = root().join(format!("data/report-knowledge/{id}.sqlite3"));
    let db = Connection::open(&db_path).unwrap();

    let mut near_zero = vec![0.0_f32; 768];
    near_zero[0] = 0.0001;
    near_zero[1] = 0.999999995;
    db.execute(
        "UPDATE chunk SET model='gemini-embedding-001', vector=?1 WHERE report_id IN (SELECT id FROM report WHERE digest=?2)",
        params![encode_vec(&near_zero), unrelated.sha256],
    )
    .unwrap();

    let mut high = vec![0.0_f32; 768];
    high[0] = 0.92;
    high[1] = 0.39;
    db.execute(
        "UPDATE chunk SET model='gemini-embedding-001', vector=?1 WHERE report_id IN (SELECT id FROM report WHERE digest=?2)",
        params![encode_vec(&high), relevant.sha256],
    )
    .unwrap();
    drop(db);

    let progress = RunProgress::default();
    let hits = search_with_progress(&id, "unrelated query", true, &progress).unwrap();
    assert!(
        !hits.iter().any(|h| h.sha256 == unrelated.sha256),
        "near-zero cosine (~0.0001) must abstain, got {} hits",
        hits.len()
    );
    assert!(hits.iter().any(|h| h.sha256 == relevant.sha256));
}

#[test]
fn c05_version_change_preserves_historical_citation_and_updates_current() {
    let id = register("c05-versions");
    let chat = "11111111-1111-4111-8111-111111111111";

    let v1 = import_report(
        &id,
        "refund.md",
        ReportKind::BusinessAnalysis,
        "# Asterplum returns\nAsterplum purchases qualify for a refund through day 7. Reference VIOLET731.",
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
    assert_eq!(r1.reports.len(), 1);
    assert_eq!(r1.reports[0].sha256, v1.sha256);
    assert!(r1.reports[0].text.contains("day 7"));

    // Update Alpha to day-10 version
    let v2 = import_report(
        &id,
        "refund.md",
        ReportKind::BusinessAnalysis,
        "# Asterplum returns\nAsterplum purchases qualify for a refund through day 10. Reference VIOLET710.",
        false,
    )
    .unwrap();

    // New question uses current active version (day 10)
    let t2 = conversations::begin(
        Some(&id),
        chat,
        "What is the current Asterplum refund deadline?",
    )
    .unwrap();
    let p2 = RunProgress::default();
    p2.bind_provider_conversation(t2.provider_scope).unwrap();
    let r2 = conversations::answer_report_turn(&id, chat, t2.sequence, false, &p2).unwrap();
    assert_eq!(r2.reports[0].sha256, v2.sha256);
    assert!(r2.reports[0].text.contains("day 10"));

    let reopened = ui_automation::workspace::report_knowledge::get_coverage(&id).unwrap();
    assert_eq!(reopened.active_documents, 1);
    assert_eq!(reopened.documents[0].version, 2);
    // Verify v1 is still readable with version=1, is_active=false via search_with_progress(current=false)
    let all = search_with_progress(&id, "VIOLET731", false, &RunProgress::default()).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].version, 1);
    assert!(!all[0].is_active);
    assert!(all[0].text.contains("day 7"));
}

#[test]
fn c06_conflicting_current_policies_surface_disagreement() {
    let id = register("c06-conflict");
    let chat = "33333333-3333-4333-8333-333333333333";
    import_report(
        &id,
        "refund.md",
        ReportKind::BusinessAnalysis,
        "# Asterplum returns\nAsterplum purchases qualify for a refund through day 7. Reference VIOLET731.",
        false,
    )
    .unwrap();
    import_report(
        &id,
        "warranty-policy.md",
        ReportKind::BusinessAnalysis,
        "# Asterplum warranty\nAsterplum purchases qualify for a refund through day 14. Reference TEAL714.",
        false,
    )
    .unwrap();

    let turn =
        conversations::begin(Some(&id), chat, "What is the Asterplum refund deadline?").unwrap();
    let progress = RunProgress::default();
    progress
        .bind_provider_conversation(turn.provider_scope)
        .unwrap();
    let reply =
        conversations::answer_report_turn(&id, chat, turn.sequence, false, &progress).unwrap();
    assert_eq!(reply.reports.len(), 2);
    assert!(
        reply
            .answer
            .contains("Conflicting current policies detected"),
        "expected conflict notice, got: {}",
        reply.answer
    );
    assert!(reply.answer.contains("[R1]") && reply.answer.contains("[R2]"));
}

#[test]
fn document_management_keeps_versions_scoped_and_updates_search() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use ui_automation::workspace::report_knowledge::{
        ReportDocumentKey, edit_document, remove_document, replace_document,
    };

    let id = register("managed-documents");
    let another = register("managed-documents-other-workspace");
    let original = import_report(
        &id,
        "orders.txt",
        ReportKind::Other,
        "Original COPPER672.",
        false,
    )
    .unwrap();
    import_report(
        &another,
        "orders.txt",
        ReportKind::Other,
        "Original COPPER672.",
        false,
    )
    .unwrap();
    import_report(
        &id,
        "unrelated.txt",
        ReportKind::TestReport,
        "Independent VIOLET511.",
        false,
    )
    .unwrap();

    let original_key = ReportDocumentKey {
        name: original.name,
        kind: ReportKind::Other,
        origin: "imported_reference".into(),
        sha256: original.sha256,
    };
    assert!(edit_document(&id, &original_key, "unrelated.txt", ReportKind::TestReport).is_err());
    edit_document(
        &id,
        &original_key,
        "order checks.txt",
        ReportKind::TestReport,
    )
    .unwrap();
    let hits = search_with_progress(&id, "COPPER672", false, &RunProgress::default()).unwrap();
    assert_eq!(hits[0].name, "order checks.txt");
    assert!(hits[0].source_ref.starts_with("order checks.txt:"));
    assert_eq!(hits[0].kind, "test_report");

    let renamed_key = ReportDocumentKey {
        name: "order checks.txt".into(),
        kind: ReportKind::TestReport,
        ..original_key
    };
    let replacement = replace_document(
        &id,
        &renamed_key,
        "another-filename.txt",
        &STANDARD.encode("Replacement TEAL490."),
        false,
    )
    .unwrap();
    assert_eq!(replacement.name, renamed_key.name);
    assert!(remove_document(&id, &renamed_key).is_err());
    let coverage = get_coverage(&id).unwrap();
    assert_eq!(coverage.active_documents, 2);
    assert!(
        coverage
            .documents
            .iter()
            .any(|doc| { doc.name == renamed_key.name && doc.publish_state == "superseded" })
    );
    let hits = search_with_status(&id, "TEAL490", false, true, &RunProgress::default()).unwrap();
    assert_eq!(hits.hits[0].sha256, replacement.sha256);
    let current_key = ReportDocumentKey {
        sha256: replacement.sha256,
        ..renamed_key
    };
    remove_document(&id, &current_key).unwrap();
    let remaining = get_coverage(&id).unwrap();
    assert_eq!(remaining.documents.len(), 1);
    assert_eq!(remaining.documents[0].name, "unrelated.txt");
    assert!(
        search_with_progress(&id, "TEAL490", false, &RunProgress::default())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        get_coverage(&another).unwrap().documents[0].name,
        "orders.txt"
    );
}

#[test]
fn embedding_failure_keeps_first_and_duplicate_imports_searchable_and_retryable() {
    use ui_automation::workspace::report_knowledge::resume_indexing_with_embedder;

    let id = register("embedding-fallback");
    let kind = ReportKind::BusinessAnalysis;
    let existing = "# Checkout\nThe refund receipt includes REFUND-CHECK-912.";
    let first = "# Delivery\nThe tracking form includes DELIVERY-CHECK-613.";
    import_report(&id, "existing.md", kind, existing, false).unwrap();

    for (name, text, query) in [
        ("existing.md", existing, "REFUND-CHECK-912"),
        ("first.md", first, "DELIVERY-CHECK-613"),
    ] {
        let receipt = import_report_with_embedder(&id, name, kind, text, true, |_| {
            Err("Synthetic provider unavailable".into())
        })
        .unwrap();
        assert_eq!(receipt.embedding_model, None);
        assert_eq!(
            receipt.embedding_warning.as_deref(),
            Some("Synthetic provider unavailable")
        );
        let hits = search_with_progress(&id, query, false, &RunProgress::default()).unwrap();
        assert!(
            hits.iter()
                .any(|hit| hit.name == name && hit.text.contains(query))
        );
    }

    let coverage =
        resume_indexing_with_embedder(&id, |texts| Ok(vec![vec![0.5; 768]; texts.len()])).unwrap();
    assert_eq!(coverage.active_documents, 2);
    assert_eq!(coverage.valid_vectors, coverage.total_chunks);
    assert_eq!(coverage.failed_chunks, 0);
    assert!(coverage.last_error.is_none());
}

#[test]
fn c07_interrupted_reindex_preserves_active_and_rejects_malformed_vectors() {
    let id = register("c07-atomic");
    let v1 = import_report(
        &id,
        "multi.md",
        ReportKind::BusinessAnalysis,
        "# Multi v1\nOriginal active version V1MARKER.",
        false,
    )
    .unwrap();

    // Build a >8 chunk document (2 embedding batches) and fail batch 2.
    let big_body = (1..=10)
        .map(|i| format!("Section {i}: {}", "A".repeat(1_600)))
        .collect::<Vec<_>>()
        .join("\n");
    let calls = AtomicUsize::new(0);
    let err = import_report_with_embedder(
        &id,
        "multi.md",
        ReportKind::BusinessAnalysis,
        &big_body,
        true,
        |texts| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            if n == 1 {
                Err("simulated batch 2 failure".into())
            } else {
                Ok(vec![vec![0.5_f32; 768]; texts.len()])
            }
        },
    )
    .unwrap_err();
    assert!(err.contains("simulated batch 2 failure"));

    // Active version must still be v1, and coverage must surface the failed reindex.
    let cov = get_coverage(&id).unwrap();
    assert_eq!(cov.active_documents, 1);
    assert!(cov.failed_chunks > 0);
    assert!(
        cov.last_error
            .as_deref()
            .is_some_and(|e| e.contains("simulated batch 2 failure"))
    );
    let hits = search_with_progress(&id, "V1MARKER", false, &RunProgress::default()).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].sha256, v1.sha256);

    // Retry succeeds and promotes v2; second identical import skips embedder (0 calls).
    let retry_calls = AtomicUsize::new(0);
    let mut good_vec = vec![0.0_f32; 768];
    good_vec[0] = 1.0;
    let v2 = import_report_with_embedder(
        &id,
        "multi.md",
        ReportKind::BusinessAnalysis,
        &big_body,
        true,
        |texts| {
            retry_calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![good_vec.clone(); texts.len()])
        },
    )
    .unwrap();
    assert_eq!(retry_calls.load(Ordering::SeqCst), 2);
    let _ = import_report_with_embedder(
        &id,
        "multi.md",
        ReportKind::BusinessAnalysis,
        &big_body,
        true,
        |_texts| panic!("repeat import of identical digest must not call embedder"),
    )
    .unwrap();

    let cov2 = get_coverage(&id).unwrap();
    assert_eq!(cov2.readiness, "Ready");
    assert_eq!(cov2.valid_vectors, cov2.total_chunks);

    // Corrupt one chunk with a wrong-size vector and verify valid_vectors excludes it.
    let db_path = root().join(format!("data/report-knowledge/{id}.sqlite3"));
    let db = Connection::open(&db_path).unwrap();
    db.execute(
        "UPDATE chunk SET vector=?1 WHERE report_id IN (SELECT id FROM report WHERE digest=?2) AND ordinal=0",
        params![vec![1_u8, 2, 3, 4], v2.sha256],
    )
    .unwrap();
    drop(db);
    let cov3 = get_coverage(&id).unwrap();
    assert_eq!(cov3.valid_vectors, cov3.total_chunks - 1);
    assert_eq!(cov3.readiness, "Partially embedded");
}

#[test]
fn c08_beyond_char_450_and_legacy_schema_upgrade() {
    let id = register("c08-long-and-legacy");
    let filler = "Background context about general store operations. ".repeat(11);
    assert!(filler.len() > 450);
    let body = format!(
        "# Extended policy\n{filler}Asterplum purchases qualify for a refund through day 7. Exception: custom orders are final. Reference VIOLET731."
    );
    import_report(&id, "long.md", ReportKind::BusinessAnalysis, &body, false).unwrap();

    let chat = "55555555-5555-4555-8555-555555555555";
    let turn = conversations::begin(
        Some(&id),
        chat,
        "What does the policy report say about the Asterplum exception?",
    )
    .unwrap();
    let progress = RunProgress::default();
    progress
        .bind_provider_conversation(turn.provider_scope)
        .unwrap();
    let reply =
        conversations::answer_report_turn(&id, chat, turn.sequence, false, &progress).unwrap();
    assert!(
        reply.answer.contains("VIOLET731") && reply.answer.contains("custom orders are final"),
        "matched sentence beyond char 450 must reach answer: {}",
        reply.answer
    );

    // Legacy schema without query_vector table and with 2 historical versions
    let legacy_id = register("c08-legacy-db");
    let legacy_path = root().join(format!("data/report-knowledge/{legacy_id}.sqlite3"));
    let legacy = Connection::open(&legacy_path).unwrap();
    legacy
        .execute_batch(
            "CREATE TABLE report (
                id INTEGER PRIMARY KEY, name TEXT NOT NULL, digest TEXT NOT NULL,
                kind TEXT NOT NULL, origin TEXT NOT NULL, UNIQUE(name, digest, kind, origin));
             CREATE TABLE chunk (
                report_id INTEGER NOT NULL REFERENCES report(id) ON DELETE CASCADE,
                ordinal INTEGER NOT NULL, start_line INTEGER NOT NULL, end_line INTEGER NOT NULL,
                text TEXT NOT NULL, model TEXT, vector BLOB, PRIMARY KEY(report_id, ordinal));
             INSERT INTO report VALUES (1, 'legacy.md', 'legacydigest1', 'business_analysis', 'imported_reference');
             INSERT INTO chunk VALUES (1, 0, 1, 2, '# Legacy\nAsterplum legacy refund is 30 days. LEGACY30', NULL, NULL);
             INSERT INTO report VALUES (2, 'legacy.md', 'legacydigest2', 'business_analysis', 'imported_reference');
             INSERT INTO chunk VALUES (2, 0, 1, 2, '# Legacy\nAsterplum legacy refund is 14 days. LEGACY14', NULL, NULL);",
        )
        .unwrap();
    drop(legacy);

    let cov = get_coverage(&legacy_id).unwrap();
    assert_eq!(cov.active_documents, 1);
    assert!(cov.documents[0].ambiguous_version);

    let legacy_hits =
        search_with_progress(&legacy_id, "legacy refund", false, &RunProgress::default()).unwrap();
    assert_eq!(legacy_hits.len(), 2);
    assert_eq!(legacy_hits[0].sha256, "legacydigest2");
    assert!(legacy_hits[0].text.contains("LEGACY14"));
}

#[test]
fn resuming_cloud_indexing_never_includes_local_reports() {
    use ui_automation::workspace::report_knowledge::{
        rebuild_index, resume_indexing_with_embedder,
    };
    let id = register("consent-scope");
    let kind = ReportKind::BusinessAnalysis;
    import_report(&id, "private.md", kind, "Private local requirement", false).unwrap();
    let text = "Synthetic opted in requirement";
    let _ =
        import_report_with_embedder(
            &id,
            "public.md",
            kind,
            text,
            true,
            |_| Err("offline".into()),
        );
    let mut sent = Vec::new();
    resume_indexing_with_embedder(&id, |batch| {
        sent.extend_from_slice(batch);
        Ok(vec![vec![0.01; 768]; batch.len()])
    })
    .unwrap();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("Synthetic opted in"));
    import_report(&id, "public.md", kind, text, false).unwrap();
    assert_eq!(get_coverage(&id).unwrap().valid_vectors, 0);
    let cov = rebuild_index(&id, true).unwrap();
    assert_eq!(cov.valid_vectors, 0);
    resume_indexing_with_embedder(&id, |_| panic!("no consent")).unwrap();
}

#[test]
fn handover_catalog_enumerates_every_declared_id_across_pages() {
    use ui_automation::workspace::{
        report_knowledge::import_report_bytes,
        test_catalog::{TestCaseCategory, TestCatalogQuery, query_unified_catalog},
    };
    let expected: std::collections::BTreeMap<String, String> = serde_json::from_str(include_str!(
        "../QA-Forge-Handover/Sample-Test-Cases/SPIL-Mini-ERP-Expected-Results.json"
    ))
    .unwrap();
    assert_eq!(expected.len(), 63);
    for ext in ["md", "pdf"] {
        let id = register(&format!("handover-{ext}"));
        let filename = format!("SPIL-Mini-ERP-Test-Catalog.{ext}");
        let data = fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("QA-Forge-Handover/Sample-Test-Cases")
                .join(&filename),
        )
        .unwrap();
        import_report_bytes(&id, &filename, ReportKind::Other, &data, false).unwrap();
        let mut ids = std::collections::BTreeSet::new();
        loop {
            let page = query_unified_catalog(
                &id,
                &TestCatalogQuery {
                    category: Some(TestCaseCategory::Documented),
                    offset: ids.len(),
                    limit: Some(11),
                    topic: None,
                    requirement_id: None,
                },
            )
            .unwrap();
            assert_eq!(
                page.total_count,
                63,
                "{ext} first page {:?}",
                page.items.iter().map(|c| &c.id).collect::<Vec<_>>()
            );
            assert!(!page.items.is_empty());
            for c in page.items {
                assert!(expected.contains_key(&c.id), "{ext} unexpected {}", c.id);
                assert!(ids.insert(c.id));
            }
            if !page.has_more {
                break;
            }
        }
        assert_eq!(ids.len(), expected.len());
    }
}
